use std::ops::Range;

use gpui::{
    px, AnyElement, App, FontStyle, FontWeight, HighlightStyle, InteractiveText, IntoElement,
    SharedString, StrikethroughStyle, StyledText, UnderlineStyle, WeakEntity, Window,
};

use crate::markdown::InlineSpan;
use crate::security::LinkDisposition;
use crate::theme::ThemePalette;

use super::c;
use super::view::JasperGpuView;

#[derive(Debug, Clone)]
pub(super) enum InlineClickAction {
    OpenExternal(String),
    ConfirmExternal {
        scheme: String,
        url: String,
    },
    BlockedLink {
        reason: String,
    },
    OpenWikilink {
        target: String,
    },
    /// Relative Markdown link, resolved against the current note's folder.
    OpenRelative {
        url: String,
    },
}

pub(super) fn render_inline_element(
    id_prefix: impl Into<SharedString>,
    spans: &[InlineSpan],
    palette: ThemePalette,
    view: WeakEntity<JasperGpuView>,
) -> AnyElement {
    let mut text = String::new();
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut click_ranges: Vec<Range<usize>> = Vec::new();
    let mut click_actions: Vec<InlineClickAction> = Vec::new();

    for span in spans {
        match span {
            InlineSpan::Text(t) => {
                text.push_str(t);
            }
            InlineSpan::Code(code) => {
                let start = text.len();
                text.push_str(code);
                let end = text.len();
                highlights.push((
                    start..end,
                    HighlightStyle {
                        color: Some(c(palette.accent_text).into()),
                        background_color: Some(c(palette.panel_bg).into()),
                        ..Default::default()
                    },
                ));
            }
            InlineSpan::Strong(s) => {
                let start = text.len();
                text.push_str(s);
                let end = text.len();
                highlights.push((
                    start..end,
                    HighlightStyle {
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    },
                ));
            }
            InlineSpan::Emphasis(s) => {
                let start = text.len();
                text.push_str(s);
                let end = text.len();
                highlights.push((
                    start..end,
                    HighlightStyle {
                        font_style: Some(FontStyle::Italic),
                        color: Some(c(palette.text_muted).into()),
                        ..Default::default()
                    },
                ));
            }
            InlineSpan::Strikethrough(s) => {
                let start = text.len();
                text.push_str(s);
                let end = text.len();
                highlights.push((
                    start..end,
                    HighlightStyle {
                        color: Some(c(palette.text_muted).into()),
                        strikethrough: Some(StrikethroughStyle {
                            thickness: px(1.0),
                            color: Some(c(palette.text_muted).into()),
                        }),
                        ..Default::default()
                    },
                ));
            }
            InlineSpan::Highlight { color, text: body } => {
                let start = text.len();
                text.push_str(body);
                let end = text.len();
                highlights.push((
                    start..end,
                    HighlightStyle {
                        background_color: Some(c(palette.highlight_bg(color.as_deref())).into()),
                        ..Default::default()
                    },
                ));
            }
            InlineSpan::Embed { target, alias } => {
                let display = alias.as_deref().unwrap_or(target.as_str());
                let start = text.len();
                text.push_str(&format!("[embed: {display}]"));
                let end = text.len();
                highlights.push((
                    start..end,
                    HighlightStyle {
                        color: Some(c(palette.info).into()),
                        background_color: Some(c(palette.panel_bg).into()),
                        ..Default::default()
                    },
                ));
                click_ranges.push(start..end);
                click_actions.push(InlineClickAction::OpenWikilink {
                    target: target.clone(),
                });
            }
            InlineSpan::Wikilink { target, alias } => {
                let display = alias.as_deref().unwrap_or(target.as_str());
                let start = text.len();
                text.push_str(display);
                let end = text.len();
                highlights.push((
                    start..end,
                    HighlightStyle {
                        color: Some(c(palette.link).into()),
                        underline: Some(UnderlineStyle {
                            thickness: px(1.0),
                            color: Some(c(palette.link).into()),
                            wavy: false,
                        }),
                        ..Default::default()
                    },
                ));
                click_ranges.push(start..end);
                click_actions.push(InlineClickAction::OpenWikilink {
                    target: target.clone(),
                });
            }
            InlineSpan::Image {
                alt,
                url,
                disposition,
            } => {
                let start = text.len();
                let label = if alt.is_empty() {
                    "image"
                } else {
                    alt.as_str()
                };
                text.push_str(&format!("[image: {label}]"));
                let end = text.len();
                let color = match disposition {
                    LinkDisposition::Blocked { .. } => palette.destructive,
                    _ => palette.info,
                };
                highlights.push((
                    start..end,
                    HighlightStyle {
                        color: Some(c(color).into()),
                        background_color: Some(c(palette.panel_bg).into()),
                        ..Default::default()
                    },
                ));
                click_ranges.push(start..end);
                click_actions.push(action_for_link(url, disposition));
            }
            InlineSpan::Link {
                label,
                url,
                disposition,
            } => {
                let start = text.len();
                text.push_str(label);
                if matches!(disposition, LinkDisposition::Blocked { .. }) {
                    text.push_str(" [blocked URI]");
                }
                let end = text.len();
                let (color, wavy) = match disposition {
                    LinkDisposition::Blocked { .. } => (palette.destructive, true),
                    LinkDisposition::ConfirmScheme { .. } => (palette.warning, false),
                    _ => (palette.link, false),
                };
                highlights.push((
                    start..end,
                    HighlightStyle {
                        color: Some(c(color).into()),
                        underline: Some(UnderlineStyle {
                            thickness: px(1.0),
                            color: Some(c(color).into()),
                            wavy,
                        }),
                        ..Default::default()
                    },
                ));
                click_ranges.push(start..end);
                click_actions.push(action_for_link(url, disposition));
            }
            InlineSpan::Tag(tag) => {
                let start = text.len();
                text.push_str(tag);
                let end = text.len();
                highlights.push((
                    start..end,
                    HighlightStyle {
                        color: Some(c(palette.accent_text).into()),
                        background_color: Some(c(palette.active_bg).into()),
                        ..Default::default()
                    },
                ));
            }
        }
    }

    if text.is_empty() {
        text.push(' ');
    }

    let styled = StyledText::new(SharedString::from(text)).with_highlights(highlights);
    if click_ranges.is_empty() {
        return styled.into_any_element();
    }

    let id = id_prefix.into();
    InteractiveText::new(id, styled)
        .on_click(
            click_ranges,
            move |range_ix, _window: &mut Window, cx: &mut App| {
                if let Some(action) = click_actions.get(range_ix).cloned() {
                    let _ = view.update(cx, |this, cx| {
                        this.handle_inline_action(action, cx);
                    });
                }
            },
        )
        .into_any_element()
}

fn action_for_link(url: &str, disposition: &LinkDisposition) -> InlineClickAction {
    match disposition {
        LinkDisposition::ExternalHttp | LinkDisposition::ExternalContact => {
            InlineClickAction::OpenExternal(url.to_string())
        }
        LinkDisposition::ConfirmScheme { scheme } => InlineClickAction::ConfirmExternal {
            scheme: scheme.clone(),
            url: url.to_string(),
        },
        LinkDisposition::Relative => InlineClickAction::OpenRelative {
            url: url.to_string(),
        },
        // `jasper-vault://` is the Tauri webview's session-scoped media scheme;
        // handing it to the OS URL handler is never correct.
        LinkDisposition::VaultProtocol => InlineClickAction::BlockedLink {
            reason: "internal jasper-vault URL".to_string(),
        },
        LinkDisposition::Blocked { reason } => InlineClickAction::BlockedLink {
            reason: reason.clone(),
        },
    }
}
