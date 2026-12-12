use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use gpui::{canvas, div, list, prelude::*, px, Context, ListAlignment, ListState, Window};
use jasper_core::security::FileNode;

use crate::buffer::Revision;
use crate::markdown::DocumentIr;
use crate::telemetry::FrameSample;
use crate::theme::{ContrastMode, Rgba};
use crate::DocumentSession;

use super::chrome::{render_sidebar, render_status_banner, render_status_bar, render_toolbar};
use super::render_blocks::render_document_block;
use super::{c, SAMPLES};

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
    pub(super) cached_ir: Rc<DocumentIr>,
    /// `DocumentSession::cache_key()` of `cached_ir`; keyed on session id too,
    /// since every newly opened note starts at `Revision(0)`.
    cached_key: Option<(u64, Revision)>,
    pub(super) blocks_list: ListState,
    pub(super) vault_root: Option<PathBuf>,
    /// Markdown notes for the sidebar. `Rc` so each frame's render shares the
    /// list instead of deep-cloning every `FileNode`.
    pub(super) vault_files: Rc<[FileNode]>,
    /// Every vault file path (notes + attachments) for link resolution.
    pub(super) vault_all_paths: Rc<[String]>,
    pub(super) active_sample: usize,
    /// Per-vault accent from `.jasper/*.json`; `None` while showing samples.
    pub(super) vault_accent: Option<Rgba>,
    pub(super) status_notice: Option<StatusNotice>,
    pending_sample: Rc<RefCell<Option<FrameSample>>>,
    /// When the previous frame's probe painted; feeds `FrameSample::interval_us`.
    last_paint: Rc<Cell<Option<Instant>>>,
    /// Status-bar GPU label from `Window::gpu_specs()`, probed once. gpui
    /// 0.2.2 only reports it on Linux (Vulkan); `None` on macOS and Windows.
    pub(super) gpu_label: Option<String>,
    gpu_probed: bool,
    /// Bumped per navigation request; stale background results are dropped.
    pub(super) nav_generation: u64,
}

impl JasperGpuView {
    /// Starts on the built-in sample notes; call `open_path_on_disk` to load a vault.
    pub fn new() -> Self {
        let first = &SAMPLES[0];
        let mut session = DocumentSession::open(first.path, first.body)
            .expect("built-in sample note is valid and within size limits");
        let (ir, _) = session.ensure_ir();
        let cached_ir = Rc::new(ir.clone());
        let cached_key = Some(session.cache_key());
        let blocks_list = ListState::new(cached_ir.blocks.len(), ListAlignment::Top, px(200.0));

        Self {
            session,
            cached_ir,
            cached_key,
            blocks_list,
            vault_root: None,
            vault_files: Rc::from(Vec::new()),
            vault_all_paths: Rc::from(Vec::new()),
            active_sample: 0,
            vault_accent: None,
            status_notice: None,
            pending_sample: Rc::new(RefCell::new(None)),
            last_paint: Rc::new(Cell::new(None)),
            gpu_label: None,
            gpu_probed: false,
            nav_generation: 0,
        }
    }

    /// Swaps in a newly opened note, carrying over view preferences and telemetry.
    pub(super) fn replace_session(&mut self, mut next: DocumentSession) {
        next.theme_id = self.session.theme_id;
        next.contrast = self.session.contrast;
        next.typography = self.session.typography;
        next.telemetry = self.session.telemetry.clone();
        self.session = next;
        self.status_notice = None;
        self.sync_ir_and_list();
    }

    fn sync_ir_and_list(&mut self) -> u64 {
        let key = self.session.cache_key();
        if self.cached_key == Some(key) {
            return 0;
        }
        let (ir, parse_us) = self.session.ensure_ir();
        let next_ir = Rc::new(ir.clone());
        self.blocks_list.reset(next_ir.blocks.len());
        self.cached_ir = next_ir;
        self.cached_key = Some(key);
        parse_us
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.gpu_probed {
            self.gpu_probed = true;
            self.gpu_label = window.gpu_specs().map(|specs| {
                // Software rasterizers (llvmpipe/lavapipe) are the usual reason
                // a Linux run misses 120 Hz, so call it out explicitly.
                if specs.is_software_emulated {
                    format!("software rendering ({})", specs.device_name)
                } else {
                    specs.device_name
                }
            });
        }

        if let Some(prev) = self.pending_sample.borrow_mut().take() {
            self.session.record_frame(prev);
        }

        let parse_us = self.sync_ir_and_list();
        let mut palette = self.session.palette();
        if let Some(accent) = self.vault_accent {
            palette = palette.with_accent(accent);
        }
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
        let last_paint = self.last_paint.clone();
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
                let interval_us = FrameSample::interval_from(last_paint.replace(Some(now)), now);
                *pending_for_paint.borrow_mut() = Some(FrameSample {
                    parse_us: p.parse_us,
                    layout_us,
                    paint_us,
                    interval_us,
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
