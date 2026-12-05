use gpui::{div, prelude::*, px, AnyElement, FontWeight, SharedString, WeakEntity};

use crate::markdown::{BlockKind, DocumentBlock};
use crate::theme::{ThemePalette, TypographyMetrics};

use super::c;
use super::render_inlines::render_inline_element;
use super::view::JasperGpuView;

pub(super) fn render_document_block(
    block_ix: usize,
    block: &DocumentBlock,
    palette: ThemePalette,
    typography: TypographyMetrics,
    view: WeakEntity<JasperGpuView>,
) -> AnyElement {
    let measure = typography.max_measure_px;
    let body_size = typography.editor_size_px;

    let inner = match &block.kind {
        BlockKind::Heading { level, spans } => {
            let size_px = match level {
                1 => body_size * 1.65,
                2 => body_size * 1.35,
                3 => body_size * 1.15,
                _ => body_size,
            };
            div()
                .text_size(px(size_px))
                .font_weight(FontWeight::BOLD)
                .mt_3()
                .mb_1()
                .child(render_inline_element(
                    SharedString::from(format!("blk-{block_ix}-h")),
                    spans,
                    palette,
                    view,
                ))
                .into_any_element()
        }
        BlockKind::Paragraph { spans } => div()
            .my_1()
            .text_size(px(body_size))
            .child(render_inline_element(
                SharedString::from(format!("blk-{block_ix}-p")),
                spans,
                palette,
                view,
            ))
            .into_any_element(),
        BlockKind::Callout { title, lines, .. } => div()
            .my_2()
            .p_3()
            .rounded_md()
            .bg(c(palette.panel_bg))
            .border_1()
            .border_color(c(palette.info))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(palette.info))
                    .child(title.clone()),
            )
            .children(lines.iter().enumerate().map(|(line_ix, line_spans)| {
                let v = view.clone();
                div()
                    .text_color(c(palette.text))
                    .child(render_inline_element(
                        SharedString::from(format!("blk-{block_ix}-c-{line_ix}")),
                        line_spans,
                        palette,
                        v,
                    ))
            }))
            .into_any_element(),
        BlockKind::Blockquote { spans } => div()
            .my_2()
            .p_2()
            .rounded_sm()
            .bg(c(palette.panel_bg))
            .border_l_2()
            .border_color(c(palette.accent))
            .text_color(c(palette.text_muted))
            .child(render_inline_element(
                SharedString::from(format!("blk-{block_ix}-q")),
                spans,
                palette,
                view,
            ))
            .into_any_element(),
        BlockKind::CodeFence { language, code } => div()
            .my_2()
            .p_3()
            .rounded_sm()
            .bg(c(palette.sidebar_bg))
            .border_1()
            .border_color(c(palette.border))
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(c(palette.text_muted)).child(
                if language.is_empty() {
                    "code".to_string()
                } else {
                    language.clone()
                },
            ))
            .child(div().text_sm().font_family("monospace").child(code.clone()))
            .into_any_element(),
        BlockKind::TaskItem {
            checked,
            indent,
            spans,
        } => div()
            .pl(px((*indent as f32) * 16.0))
            .py_0p5()
            .flex()
            .gap_2()
            .items_start()
            .child(div().text_color(c(palette.accent_text)).child(if *checked {
                "[x]"
            } else {
                "[ ]"
            }))
            .child(div().flex_1().child(render_inline_element(
                SharedString::from(format!("blk-{block_ix}-t")),
                spans,
                palette,
                view,
            )))
            .into_any_element(),
        BlockKind::ListItem {
            ordered,
            number,
            indent,
            spans,
        } => {
            let marker = if *ordered {
                format!("{}.", number.unwrap_or(1))
            } else {
                "•".to_string()
            };
            div()
                .pl(px((*indent as f32) * 16.0))
                .py_0p5()
                .flex()
                .gap_2()
                .items_start()
                .child(div().text_color(c(palette.text_muted)).child(marker))
                .child(div().flex_1().child(render_inline_element(
                    SharedString::from(format!("blk-{block_ix}-l")),
                    spans,
                    palette,
                    view,
                )))
                .into_any_element()
        }
        BlockKind::HorizontalRule => div()
            .my_3()
            .h(px(1.0))
            .w_full()
            .bg(c(palette.border))
            .into_any_element(),
    };

    div()
        .w_full()
        .flex()
        .justify_center()
        .child(div().w_full().max_w(px(measure)).child(inner))
        .into_any_element()
}
