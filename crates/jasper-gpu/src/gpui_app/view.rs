use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    canvas, div, list, prelude::*, px, Context, ListAlignment, ListState, PathPromptOptions, Window,
};
use jasper_core::security::FileNode;

use crate::buffer::Revision;
use crate::markdown::DocumentIr;
use crate::telemetry::FrameSample;
use crate::theme::ContrastMode;
use crate::DocumentSession;

use super::chrome::{render_sidebar, render_status_banner, render_status_bar, render_toolbar};
use super::render_blocks::render_document_block;
use super::render_inlines::InlineClickAction;
use super::{c, load_vault_file, load_vault_notes, SAMPLES};

#[derive(Debug, Clone)]
pub(super) enum StatusNotice {
    Info(String),
    Warning(String),
    ConfirmExternal { scheme: String, url: String },
}

struct FrameProbe {
    frame_start: Instant,
    parse_us: u64,
    prepaint_end: Option<Instant>,
    visible_lines: usize,
    total_lines: usize,
}

pub struct JasperGpuView {
    pub(super) session: DocumentSession,
    cached_ir: Rc<DocumentIr>,
    cached_rev: Option<Revision>,
    blocks_list: ListState,
    pub(super) vault_root: Option<PathBuf>,
    pub(super) vault_files: Vec<FileNode>,
    pub(super) active_sample: usize,
    status_notice: Option<StatusNotice>,
    pending_sample: Rc<RefCell<Option<FrameSample>>>,
}

impl JasperGpuView {
    pub fn new() -> Self {
        Self::with_initial_path(None)
    }

    pub fn with_initial_path(initial_path: Option<PathBuf>) -> Self {
        let first = &SAMPLES[0];
        let mut session = DocumentSession::open(first.path, first.body)
            .expect("built-in sample note is valid and within size limits");
        let (ir, _) = session.ensure_ir();
        let cached_ir = Rc::new(ir.clone());
        let cached_rev = Some(session.buffer.revision());
        let blocks_list = ListState::new(cached_ir.blocks.len(), ListAlignment::Top, px(200.0));

        let mut view = Self {
            session,
            cached_ir,
            cached_rev,
            blocks_list,
            vault_root: None,
            vault_files: Vec::new(),
            active_sample: 0,
            status_notice: None,
            pending_sample: Rc::new(RefCell::new(None)),
        };

        if let Some(path) = initial_path {
            view.open_path_on_disk(path);
        }
        view
    }

    fn open_path_on_disk(&mut self, path: PathBuf) {
        if path.is_file() {
            if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                let rel = name.to_string_lossy().into_owned();
                if let Ok((root, files)) = load_vault_notes(parent) {
                    self.vault_root = Some(root);
                    self.vault_files = files;
                    self.open_vault_rel(&rel);
                    return;
                }
            }
        }
        match load_vault_notes(&path) {
            Ok((root, files)) => {
                let first_rel = files
                    .iter()
                    .find(|n| {
                        n.name.eq_ignore_ascii_case("home.md")
                            || n.name.eq_ignore_ascii_case("readme.md")
                    })
                    .or_else(|| files.first())
                    .map(|n| n.rel_path.clone());
                self.vault_root = Some(root);
                self.vault_files = files;
                if let Some(rel) = first_rel {
                    self.open_vault_rel(&rel);
                } else {
                    self.status_notice = Some(StatusNotice::Info(
                        "Opened vault contains no .md notes.".to_string(),
                    ));
                }
            }
            Err(err) => {
                self.status_notice = Some(StatusNotice::Warning(err));
            }
        }
    }

    pub(super) fn open_vault_rel(&mut self, rel: &str) {
        let Some(root) = self.vault_root.as_ref() else {
            return;
        };
        match load_vault_file(root, rel) {
            Ok(content) => match DocumentSession::open(rel, &content) {
                Ok(mut next) => {
                    next.theme_id = self.session.theme_id;
                    next.contrast = self.session.contrast;
                    next.typography = self.session.typography;
                    next.telemetry = self.session.telemetry.clone();
                    self.session = next;
                    self.status_notice = None;
                    self.sync_ir_and_list();
                }
                Err(err) => {
                    self.status_notice = Some(StatusNotice::Warning(err.to_string()));
                }
            },
            Err(err) => {
                self.status_notice = Some(StatusNotice::Warning(err));
            }
        }
    }

    pub(super) fn select_sample(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(note) = SAMPLES.get(index) {
            if let Ok(mut next) = DocumentSession::open(note.path, note.body) {
                next.theme_id = self.session.theme_id;
                next.contrast = self.session.contrast;
                next.typography = self.session.typography;
                next.telemetry = self.session.telemetry.clone();
                self.session = next;
                self.active_sample = index;
                self.status_notice = None;
                self.sync_ir_and_list();
                cx.notify();
            }
        }
    }

    fn sync_ir_and_list(&mut self) -> u64 {
        let rev = self.session.buffer.revision();
        if self.cached_rev == Some(rev) {
            return 0;
        }
        let (ir, parse_us) = self.session.ensure_ir();
        let next_ir = Rc::new(ir.clone());
        self.blocks_list.reset(next_ir.blocks.len());
        self.cached_ir = next_ir;
        self.cached_rev = Some(rev);
        parse_us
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
                    let _ = this.update(cx, |view, cx| {
                        view.open_path_on_disk(dir);
                        cx.notify();
                    });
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
            InlineClickAction::OpenExternal(url) => {
                cx.open_url(&url);
            }
            InlineClickAction::ConfirmExternal { scheme, url } => {
                self.status_notice = Some(StatusNotice::ConfirmExternal { scheme, url });
                cx.notify();
            }
            InlineClickAction::BlockedLink { reason } => {
                self.status_notice = Some(StatusNotice::Warning(format!(
                    "Blocked unsafe link ({reason})"
                )));
                cx.notify();
            }
            InlineClickAction::OpenWikilink { target } => {
                self.resolve_and_open_wikilink(&target);
                cx.notify();
            }
        }
    }

    fn resolve_and_open_wikilink(&mut self, target: &str) {
        let clean = target.split('#').next().unwrap_or(target).trim();
        if clean.is_empty() {
            return;
        }
        if self.vault_root.is_some() {
            let with_md = if clean.to_ascii_lowercase().ends_with(".md") {
                clean.to_string()
            } else {
                format!("{clean}.md")
            };
            if let Some(found) = self
                .vault_files
                .iter()
                .find(|n| {
                    n.rel_path.eq_ignore_ascii_case(clean)
                        || n.rel_path.eq_ignore_ascii_case(&with_md)
                        || n.name.eq_ignore_ascii_case(&with_md)
                })
                .map(|n| n.rel_path.clone())
            {
                self.open_vault_rel(&found);
                return;
            }
        } else if let Some((idx, _)) = SAMPLES.iter().enumerate().find(|(_, s)| {
            let stem = s.title.strip_suffix(".md").unwrap_or(s.title);
            stem.eq_ignore_ascii_case(clean)
                || s.title.eq_ignore_ascii_case(clean)
                || s.path.eq_ignore_ascii_case(clean)
        }) {
            if let Ok(mut next) = DocumentSession::open(SAMPLES[idx].path, SAMPLES[idx].body) {
                next.theme_id = self.session.theme_id;
                next.contrast = self.session.contrast;
                next.typography = self.session.typography;
                next.telemetry = self.session.telemetry.clone();
                self.session = next;
                self.active_sample = idx;
                self.status_notice = None;
                self.sync_ir_and_list();
                return;
            }
        }
        self.status_notice = Some(StatusNotice::Info(format!(
            "Note not found in current vault: {clean}"
        )));
    }

    pub(super) fn clear_notice(&mut self, cx: &mut Context<Self>) {
        self.status_notice = None;
        cx.notify();
    }

    pub(super) fn cycle_theme_family(&mut self, cx: &mut Context<Self>) {
        self.session.theme_id = self.session.theme_id.next_family();
        cx.notify();
    }

    pub(super) fn toggle_scheme(&mut self, cx: &mut Context<Self>) {
        self.session.theme_id = self.session.theme_id.toggle_scheme();
        cx.notify();
    }

    pub(super) fn toggle_contrast(&mut self, cx: &mut Context<Self>) {
        self.session.contrast = match self.session.contrast {
            ContrastMode::Standard => ContrastMode::High,
            ContrastMode::High => ContrastMode::Standard,
        };
        cx.notify();
    }
}

impl Default for JasperGpuView {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for JasperGpuView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(prev) = self.pending_sample.borrow_mut().take() {
            self.session.record_frame(prev);
        }

        let parse_us = self.sync_ir_and_list();
        let palette = self.session.palette();
        let typography = self.session.typography;
        let total_lines = self.session.buffer.line_count();

        let probe = Rc::new(RefCell::new(FrameProbe {
            frame_start: Instant::now(),
            parse_us,
            prepaint_end: None,
            visible_lines: 0,
            total_lines,
        }));

        let ir_for_list = self.cached_ir.clone();
        let probe_for_list = probe.clone();
        let view_weak = cx.entity().downgrade();
        let blocks_element = list(self.blocks_list.clone(), move |ix, _window, _cx| {
            let block = &ir_for_list.blocks[ix];
            probe_for_list.borrow_mut().visible_lines += block.line_range.len();
            render_document_block(ix, block, palette, typography, view_weak.clone())
        })
        .flex_1()
        .w_full();

        let sidebar_element = render_sidebar(self, palette, cx);
        let toolbar_element = render_toolbar(self, palette, cx);
        let banner_element = self
            .status_notice
            .as_ref()
            .map(|n| render_status_banner(n, palette, cx));
        let status_bar_element = render_status_bar(self, palette, total_lines);

        let probe_prepaint = probe.clone();
        let probe_paint = probe;
        let pending_for_paint = self.pending_sample.clone();
        let telemetry_probe = canvas(
            move |_bounds, _window, _cx| {
                probe_prepaint.borrow_mut().prepaint_end = Some(Instant::now());
            },
            move |_bounds, _, _window, _cx| {
                let p = probe_paint.borrow();
                let now = Instant::now();
                let prepaint_end = p.prepaint_end.unwrap_or(now);
                let layout_us = prepaint_end.duration_since(p.frame_start).as_micros() as u64;
                let paint_us = now.duration_since(prepaint_end).as_micros() as u64;
                *pending_for_paint.borrow_mut() = Some(FrameSample {
                    parse_us: p.parse_us,
                    layout_us,
                    paint_us,
                    visible_lines: p.visible_lines,
                    total_lines: p.total_lines,
                });
            },
        )
        .w(px(0.0))
        .h(px(0.0));

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(c(palette.bg))
            .text_color(c(palette.text))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(sidebar_element)
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .min_h_0()
                            .p_6()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(toolbar_element)
                            .children(banner_element)
                            .child(blocks_element),
                    ),
            )
            .child(status_bar_element)
            .child(telemetry_probe)
    }
}
