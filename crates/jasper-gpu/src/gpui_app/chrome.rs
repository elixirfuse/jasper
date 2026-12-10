use std::rc::Rc;

use gpui::{div, prelude::*, px, uniform_list, AnyElement, Context, FontWeight, SharedString};

use crate::telemetry::FrameBudget;
use crate::theme::{ContrastMode, ThemePalette};

use super::view::{JasperGpuView, StatusNotice};
use super::{c, SAMPLES};

pub(super) fn render_sidebar(
    view: &JasperGpuView,
    palette: ThemePalette,
    cx: &mut Context<JasperGpuView>,
) -> AnyElement {
    let list_body: AnyElement = if view.vault_root.is_some() {
        let files = Rc::clone(&view.vault_files);
        let active_path = view.session.path.clone();
        uniform_list(
            "vault-files",
            files.len(),
            cx.processor(move |_this, range: std::ops::Range<usize>, _window, cx| {
                let mut items = Vec::with_capacity(range.end - range.start);
                for ix in range {
                    let node = &files[ix];
                    let rel = node.rel_path.clone();
                    let active = rel == active_path;
                    let indent_px = (node.depth.min(6) as f32) * 10.0;
                    items.push(
                        div()
                            .id(SharedString::from(format!("vault-file-{ix}")))
                            .px_2()
                            .pl(px(8.0 + indent_px))
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_xs()
                            .bg(c(if active {
                                palette.active_bg
                            } else {
                                palette.sidebar_bg
                            }))
                            .child(node.name.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_vault_rel(rel.clone(), None, cx);
                            }))
                            .into_any_element(),
                    );
                }
                items
            }),
        )
        .flex_1()
        .w_full()
        .into_any_element()
    } else {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(SAMPLES.iter().enumerate().map(|(idx, note)| {
                let active = idx == view.active_sample;
                div()
                    .id(SharedString::from(format!("note-{idx}")))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_sm()
                    .bg(c(if active {
                        palette.active_bg
                    } else {
                        palette.sidebar_bg
                    }))
                    .child(note.title)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_sample(idx, cx);
                    }))
            }))
            .into_any_element()
    };

    div()
        .w(px(250.0))
        .h_full()
        .bg(c(palette.sidebar_bg))
        .border_r_1()
        .border_color(c(palette.border))
        .p_3()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(palette.text_muted))
                        .child("JASPER GPU VAULT"),
                )
                .child(
                    div()
                        .id("open-vault-btn")
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .border_1()
                        .border_color(c(palette.border))
                        .cursor_pointer()
                        .text_xs()
                        .child("Open Vault...")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.prompt_open_vault(cx);
                        })),
                ),
        )
        .child(list_body)
        .into_any_element()
}

pub(super) fn render_toolbar(
    view: &JasperGpuView,
    palette: ThemePalette,
    cx: &mut Context<JasperGpuView>,
) -> AnyElement {
    let scheme_label = if view.session.theme_id.is_dark() {
        "Light Mode"
    } else {
        "Dark Mode"
    };
    let contrast_label = match view.session.contrast {
        ContrastMode::Standard => "Contrast: AA",
        ContrastMode::High => "Contrast: AAA",
    };
    let family_label = format!("Theme: {}", view.session.theme_id.family_name());

    div()
        .flex()
        .justify_between()
        .items_center()
        .pb_2()
        .border_b_1()
        .border_color(c(palette.border))
        .child(
            div()
                .text_xs()
                .text_color(c(palette.text_muted))
                .child(view.session.path.clone()),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    toolbar_btn("cycle-family", family_label, palette).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.cycle_theme_family(cx);
                        },
                    )),
                )
                .child(
                    toolbar_btn("toggle-scheme", scheme_label, palette).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.toggle_scheme(cx);
                        },
                    )),
                )
                .child(
                    toolbar_btn("toggle-contrast", contrast_label, palette).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.toggle_contrast(cx);
                        },
                    )),
                ),
        )
        .into_any_element()
}

fn toolbar_btn(
    id: &'static str,
    label: impl Into<SharedString>,
    palette: ThemePalette,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .border_color(c(palette.border))
        .cursor_pointer()
        .text_xs()
        .child(label.into())
}

pub(super) fn render_status_banner(
    notice: &StatusNotice,
    palette: ThemePalette,
    cx: &mut Context<JasperGpuView>,
) -> AnyElement {
    let (border_c, msg, confirm_url) = match notice {
        StatusNotice::Info(m) => (palette.info, m.clone(), None),
        StatusNotice::Warning(m) => (palette.destructive, m.clone(), None),
        StatusNotice::ConfirmExternal { scheme, url } => (
            palette.warning,
            format!("Open external `{scheme}://` link? ({url})"),
            Some(url.clone()),
        ),
    };

    div()
        .mb_2()
        .px_3()
        .py_2()
        .rounded_sm()
        .bg(c(palette.panel_bg))
        .border_1()
        .border_color(c(border_c))
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_xs()
        .child(msg)
        .child(
            div()
                .flex()
                .gap_2()
                .when_some(confirm_url, |el, url| {
                    el.child(
                        div()
                            .id("confirm-open-external")
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .bg(c(palette.active_bg))
                            .cursor_pointer()
                            .child("Open")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.open_url(&url);
                                this.clear_notice(cx);
                            })),
                    )
                })
                .child(
                    div()
                        .id("dismiss-notice")
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .border_1()
                        .border_color(c(palette.border))
                        .cursor_pointer()
                        .child("Dismiss")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clear_notice(cx);
                        })),
                ),
        )
        .into_any_element()
}

pub(super) fn render_status_bar(
    view: &JasperGpuView,
    palette: ThemePalette,
    total_lines: usize,
) -> AnyElement {
    let last_sample = view.session.telemetry.latest().unwrap_or_default();
    let latest_us = last_sample.total_us();
    let vis_lines = last_sample.visible_lines;
    let p95_us = view.session.telemetry.p95_total_us();
    let dropped = view.session.telemetry.dropped_frames(FrameBudget::Hz120);
    let interval_drops = view.session.telemetry.dropped_intervals(FrameBudget::Hz120);
    let gpu = view
        .gpu_label
        .as_deref()
        .map(|label| format!(" | gpu {label}"))
        .unwrap_or_default();

    div()
        .h(px(26.0))
        .px_3()
        .bg(c(palette.sidebar_bg))
        .border_t_1()
        .border_color(c(palette.border))
        .flex()
        .items_center()
        .justify_between()
        .text_xs()
        .text_color(c(palette.text_muted))
        .child(format!(
            "{} | lines {vis_lines}/{total_lines} | frame {latest_us}us (layout {}us, paint {}us, p95 {p95_us}us, 120Hz drops {dropped}) | interval {}us (drops {interval_drops}){gpu}",
            view.session.theme_id.label(),
            last_sample.layout_us,
            last_sample.paint_us,
            last_sample.interval_us,
        ))
        .child("Zero HTML / Zero DOM / #![forbid(unsafe_code)]")
        .into_any_element()
}
