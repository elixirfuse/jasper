//! Block-level conversions: highlights, numbered lists, org blocks,
//! `{{query}}` embeds, media embeds, and the two fence/list repairs
//! (port of `blocks.ts`).

use super::codescope::outside_markdown_code;
use super::properties::parse_property_line;
use crate::markdown_output::{fence_for, markdown_fence_lines, outside_markdown_fences};
use crate::scan::ForwardFind;

/// `^^highlight^^` becomes `==highlight==` (within one line).
pub(crate) fn convert_highlights(content: &str) -> String {
    outside_markdown_code(content, &mut |segment| {
        segment
            .split('\n')
            .map(replace_highlights_line)
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn replace_highlights_line(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut closer = crate::scan::ForwardFind::new("^^");
    let mut i = 0usize;
    while i < bytes.len() {
        if line[i..].starts_with("^^") {
            if let Some(close_abs) = closer.find(line, i + 2) {
                let inner = &line[i + 2..close_abs];
                if !inner.is_empty() {
                    out.push_str("==");
                    out.push_str(inner);
                    out.push_str("==");
                    i = close_abs + 2;
                    continue;
                }
            }
        }
        let ch_len = line[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&line[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// `logseq.order-list-type:: number` markers turn their bullet into
/// `1.`-style markers (line-scoped, fence-protected).
pub(crate) fn convert_numbered_lists(content: &str) -> String {
    outside_markdown_fences(content, &mut |segment| {
        convert_numbered_list_segment(segment)
    })
}

fn convert_numbered_list_segment(content: &str) -> String {
    let lines: Vec<&str> = content.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut counters: Vec<(usize, u32)> = Vec::new();

    for (index, line) in lines.iter().enumerate() {
        if is_number_prop_line(line) {
            continue;
        }
        let Some((indent, item)) = parse_bullet_line(line) else {
            out.push((*line).to_string());
            continue;
        };
        let indent_len = indent.len();
        counters.retain(|(level, _)| *level <= indent_len);

        // The marker may stand behind the block's other properties.
        let numbered = lines[index + 1..]
            .iter()
            .take_while(|next| parse_property_line(next.trim_start_matches([' ', '\t'])).is_some())
            .find_map(|next| order_prop_indent(next))
            .is_some_and(|prop_indent| prop_indent > indent_len);

        if numbered {
            let count = counters
                .iter()
                .find(|(level, _)| *level == indent_len)
                .map(|(_, c)| *c)
                .unwrap_or(0)
                + 1;
            if let Some(slot) = counters.iter_mut().find(|(level, _)| *level == indent_len) {
                slot.1 = count;
            } else {
                counters.push((indent_len, count));
            }
            out.push(format!("{indent}{count}. {item}"));
        } else {
            if let Some(slot) = counters.iter_mut().find(|(level, _)| *level == indent_len) {
                slot.1 = 0;
            } else {
                counters.push((indent_len, 0));
            }
            out.push((*line).to_string());
        }
    }

    out.join("\n")
}

fn parse_bullet_line(line: &str) -> Option<(&str, &str)> {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let indent = &line[..indent_len];
    let rest = line[indent_len..].strip_prefix('-')?;
    let after = rest.trim_start_matches([' ', '\t']);
    if after.len() == rest.len() {
        return None;
    }
    Some((indent, after))
}

fn is_number_prop_line(line: &str) -> bool {
    order_prop_indent(line).is_some()
}

/// `(\s*)logseq.order-list-type::\s*number\s*` — the indent of a
/// numbered-list marker line.
fn order_prop_indent(line: &str) -> Option<usize> {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let rest = line[indent_len..].strip_prefix("logseq.order-list-type::")?;
    let value = rest.trim_matches([' ', '\t']);
    (value == "number").then_some(indent_len)
}

/// Deepest org-block nesting converted (see `process_org_lines`).
const MAX_ORG_NESTING: usize = 32;

const CALLOUT_TYPES: [&str; 6] = ["NOTE", "TIP", "WARNING", "IMPORTANT", "CAUTION", "EXAMPLE"];

pub(crate) struct ConvertOrgBlocksOptions {
    pub drop_queries: bool,
}

pub(crate) fn convert_org_blocks(content: &str, options: &ConvertOrgBlocksOptions) -> String {
    outside_markdown_fences(content, &mut |segment| {
        process_org_lines(&segment.split('\n').collect::<Vec<_>>(), options, true, 0).join("\n")
    })
}

/// `(\s*)(?:- )?#\+BEGIN_(\w+)[ \t]*(.*)`, case-insensitive.
fn parse_begin_line(line: &str) -> Option<(&str, String, String, bool)> {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let indent = &line[..indent_len];
    let rest = line[indent_len..].to_string();
    let lower = rest.to_lowercase();
    let (after_bullet, has_bullet) = if lower.starts_with("- ") {
        (&rest[2..], true)
    } else {
        (rest.as_str(), false)
    };
    let after_hash = after_bullet.strip_prefix("#+")?;
    let rest_lower = after_hash.to_lowercase();
    let begin_at = rest_lower.find("begin_")?;
    if begin_at != 0 {
        return None;
    }
    let after = &after_hash["begin_".len()..];
    let type_end = after
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_alphanumeric() || *c == '_')
        .map(|(idx, c)| idx + c.len_utf8())
        .last()?;
    if type_end == 0 {
        return None;
    }
    let block_type = after[..type_end].to_uppercase();
    let argument = after[type_end..].trim_matches([' ', '\t']).to_string();
    Some((indent, block_type, argument, has_bullet))
}

/// `^(\s*)(?:- )?#\+END_\w+`, case-insensitive.
fn is_end_line(line: &str) -> bool {
    let rest = line.trim_start_matches([' ', '\t']);
    let rest = rest.strip_prefix("- ").unwrap_or(rest);
    // Without the `#+`, a code line such as `end_time = 5` closed its block.
    let Some(after_hash) = rest.strip_prefix("#+") else {
        return false;
    };
    let lower = after_hash.to_lowercase();
    lower.starts_with("end_")
        && lower["end_".len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Callouts flatten indentation, so code-bearing org blocks need fences.
fn is_fenced_type(block_type: &str) -> bool {
    matches!(block_type, "QUERY" | "SRC" | "EXPORT")
}

fn fence_language(block_type: &str, argument: &str) -> String {
    if block_type == "QUERY" {
        return "query".to_string();
    }
    let first = argument.split_whitespace().next().unwrap_or("");
    let valid = !first.is_empty()
        && first
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '#' | '+' | '.' | '-'));
    if valid {
        first.to_lowercase()
    } else {
        String::new()
    }
}

fn append_org_block(
    out: &mut Vec<String>,
    rendered: Vec<String>,
    separated: bool,
    followed_by_content: bool,
) {
    if rendered.is_empty() {
        return;
    }
    if separated && !out.is_empty() && !out.last().is_some_and(|l| l.trim().is_empty()) {
        out.push(String::new());
    }
    out.extend(rendered);
    if separated && followed_by_content {
        out.push(String::new());
    }
}

fn strip_indent(line: &str, n: usize) -> &str {
    let mut i = 0usize;
    let bytes = line.as_bytes();
    while i < n && i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    &line[i..]
}

fn process_org_lines(
    lines: &[&str],
    options: &ConvertOrgBlocksOptions,
    separate_blocks: bool,
    depth: usize,
) -> Vec<String> {
    // Each nested block recurses once: past the cap the lines stay as
    // written, so a note of thousands of nested `#+BEGIN_` lines cannot
    // overflow the stack (an uncatchable abort).
    if depth >= MAX_ORG_NESTING {
        return lines.iter().map(|line| line.to_string()).collect();
    }
    // Every block's closing line, found in one pass each: scanning ahead
    // from every `#+BEGIN_` made a note of unclosed blocks quadratic
    // (20,000 took 18 s). `next_end[k]` is the first end line after `k`
    // (a fenced block takes it); `nested_end[k]` is the end line that
    // balances the begin at `k`, which is what the depth count found.
    let mut next_end: Vec<Option<usize>> = vec![None; lines.len()];
    let mut next = None;
    for k in (0..lines.len()).rev() {
        next_end[k] = next;
        if is_end_line(lines[k]) {
            next = Some(k);
        }
    }
    let mut nested_end: Vec<Option<usize>> = vec![None; lines.len()];
    let mut open: Vec<usize> = Vec::new();
    for (k, candidate) in lines.iter().enumerate() {
        if parse_begin_line(candidate).is_some() {
            open.push(k);
        } else if is_end_line(candidate) {
            if let Some(begin) = open.pop() {
                nested_end[begin] = Some(k);
            }
        }
    }

    let mut out: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];

        let Some((indent, block_type, argument, has_bullet)) = parse_begin_line(line) else {
            out.push(line.to_string());
            i += 1;
            continue;
        };

        if is_fenced_type(&block_type) {
            let Some(qend) = next_end[i] else {
                out.push(line.to_string());
                i += 1;
                continue;
            };
            if block_type == "QUERY" && options.drop_queries {
                i = qend + 1;
                continue;
            }
            // Preserve indentation within the block; it may be syntax.
            let strip_n = if has_bullet {
                indent.len() + 2
            } else {
                indent.len()
            };
            let body: Vec<String> = lines[i + 1..qend]
                .iter()
                .map(|l| strip_indent(l, strip_n).to_string())
                .collect();
            let body_refs: Vec<&str> = body.iter().map(|l| l.as_str()).collect();
            let fence = fence_for(&body_refs) + &fence_language(&block_type, &argument);
            let close = fence_for(&body_refs);
            let rendered: Vec<String> = if has_bullet {
                let mut lines_out = vec![format!("{indent}- {fence}")];
                lines_out.extend(body.iter().map(|l| {
                    if l.is_empty() {
                        String::new()
                    } else {
                        format!("{indent}  {l}")
                    }
                }));
                lines_out.push(format!("{indent}  {close}"));
                lines_out
            } else {
                let mut lines_out = vec![format!("{indent}{fence}")];
                lines_out.extend(body);
                lines_out.push(format!("{indent}{close}"));
                lines_out
            };
            let followed = lines.get(qend + 1).is_some_and(|l| !l.trim().is_empty());
            append_org_block(
                &mut out,
                rendered,
                separate_blocks && !has_bullet && indent.is_empty(),
                followed,
            );
            i = qend + 1;
            continue;
        }

        // Org blocks may nest.
        let Some(end) = nested_end[i] else {
            out.push(line.to_string());
            i += 1;
            continue;
        };

        let strip_n = if has_bullet {
            indent.len() + 2
        } else {
            indent.len()
        };
        let inner = process_org_lines(&lines[i + 1..end], options, false, depth + 1)
            .into_iter()
            .map(|l| strip_indent(&l, strip_n).to_string())
            .collect::<Vec<_>>();
        let inner_refs: Vec<&str> = inner.iter().map(|l| l.as_str()).collect();
        let rendered = render_org_block(&block_type, indent, &inner_refs, has_bullet);
        let followed = lines.get(end + 1).is_some_and(|l| !l.trim().is_empty());
        append_org_block(
            &mut out,
            rendered,
            separate_blocks && !has_bullet && indent.is_empty(),
            followed,
        );
        i = end + 1;
    }
    out
}

fn render_org_block(
    block_type: &str,
    indent: &str,
    inner: &[&str],
    has_bullet: bool,
) -> Vec<String> {
    if block_type == "COMMENT" {
        let mut out = vec![format!("{indent}%%")];
        out.extend(inner.iter().map(|line| format!("{indent}{line}")));
        out.push(format!("{indent}%%"));
        return out;
    }

    if block_type == "QUOTE" {
        if has_bullet {
            if inner.is_empty() {
                return vec![format!("{indent}- >")];
            }
            let mut out = vec![format!("{indent}- > {}", inner[0])];
            out.extend(inner[1..].iter().map(|line| {
                if line.is_empty() {
                    format!("{indent}  >")
                } else {
                    format!("{indent}  > {line}")
                }
            }));
            return out;
        }
        return inner.iter().map(|line| quote_line(indent, line)).collect();
    }

    let callout_type = if CALLOUT_TYPES.contains(&block_type) {
        block_type.to_lowercase()
    } else {
        "note".to_string()
    };

    let mut body: &[&str] = inner;
    let mut title = String::new();
    if let Some(first) = body.first() {
        let trimmed = first.trim_end_matches([' ', '\t']);
        if trimmed.starts_with("**") && trimmed.ends_with("**") && trimmed.len() > 4 {
            title = trimmed[2..trimmed.len() - 2].to_string();
            body = &body[1..];
        }
    }

    if has_bullet {
        let header = if !title.is_empty() {
            format!("{indent}- > [!{callout_type}] {title}")
        } else {
            format!("{indent}- > [!{callout_type}]")
        };
        let mut out = vec![header];
        out.extend(body.iter().map(|line| {
            if line.is_empty() {
                format!("{indent}  >")
            } else {
                format!("{indent}  > {line}")
            }
        }));
        out
    } else {
        let header = if !title.is_empty() {
            format!("{indent}> [!{callout_type}] {title}")
        } else {
            format!("{indent}> [!{callout_type}]")
        };
        let mut out = vec![header];
        out.extend(body.iter().map(|line| quote_line(indent, line)));
        out
    }
}

fn quote_line(indent: &str, line: &str) -> String {
    if line.is_empty() {
        format!("{indent}>")
    } else {
        format!("{indent}> {line}")
    }
}

/// `{{query ...}}` has no equivalent, so a query alone on its block
/// becomes a fenced block — visibly inert rather than looking like it
/// runs — and a query sitting mid-sentence is wrapped in backticks.
pub(crate) struct ConvertSimpleQueriesOptions {
    pub drop: bool,
}

pub(crate) fn convert_simple_queries(
    content: &str,
    options: &ConvertSimpleQueriesOptions,
) -> String {
    if options.drop {
        return outside_markdown_code(content, &mut |segment| {
            remove_simple_queries_inline(segment)
        });
    }

    let fenced = outside_markdown_fences(content, &mut |segment| fence_block_queries(segment));

    outside_markdown_code(&fenced, &mut |segment| wrap_simple_queries_inline(segment))
}

/// Case-sensitive `{{query`, the way the reference's block regex reads:
/// a query alone on its line (indent + optional bullet) becomes a fence.
fn try_match_block_query(text: &str) -> Option<(String, usize)> {
    let indent_len = text.len() - text.trim_start_matches([' ', '\t']).len();
    let indent = &text[..indent_len];
    let after_indent = &text[indent_len..];
    let bullet_len = if after_indent.starts_with("- ") { 2 } else { 0 };
    let body = &after_indent[bullet_len..];
    if !body.starts_with("{{query") {
        return None;
    }

    // The first `}}` whose remainder-of-line holds only whitespace.
    let mut search = 0usize;
    let close_abs = loop {
        let close = body[search..].find("}}")?;
        let close_abs = search + close;
        let after = &body[close_abs + 2..];
        let line_end = after.find('\n').unwrap_or(after.len());
        if after[..line_end].trim_matches([' ', '\t']).is_empty() {
            break close_abs;
        }
        search = close_abs + 2;
    };

    let tail = body[close_abs + 2..].split('\n').next().unwrap_or("");
    let whole_len = indent_len + bullet_len + close_abs + 2 + tail.len();

    let bullet_str = if bullet_len > 0 { "- " } else { "" };
    let inner: Vec<&str> = body[..close_abs + 2].split('\n').collect();
    let fence = fence_for(&inner);
    let body_prefix = if bullet_len > 0 {
        format!("{indent}  ")
    } else {
        indent.to_string()
    };
    let mut replacement = format!("{indent}{bullet_str}{fence}query");
    for line in &inner {
        replacement.push('\n');
        replacement.push_str(&body_prefix);
        replacement.push_str(line);
    }
    replacement.push('\n');
    replacement.push_str(&body_prefix);
    replacement.push_str(&fence);
    Some((replacement, whole_len))
}

fn fence_block_queries(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(segment.len());
    let mut i = 0usize;
    let mut at_line_start = true;
    while i < bytes.len() {
        if at_line_start {
            if let Some((replacement, consumed)) = try_match_block_query(&segment[i..]) {
                out.push_str(&replacement);
                i += consumed;
                at_line_start = false;
                continue;
            }
        }
        at_line_start = bytes[i] == b'\n';
        let ch_len = segment[i..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        out.push_str(&segment[i..i + ch_len]);
        i += ch_len;
    }
    out
}

fn remove_simple_queries_inline(segment: &str) -> String {
    remove_queries_case_insensitive(segment)
}

fn wrap_simple_queries_inline(segment: &str) -> String {
    let bytes = segment.as_bytes();
    // ASCII-only lowering keeps byte offsets shared with the original:
    // Unicode lowering changes lengths (`İ` grows a byte) and panicked.
    let lower = segment.to_ascii_lowercase();
    let mut out = String::with_capacity(segment.len());
    let mut closer = ForwardFind::new("}}");
    let mut i = 0usize;
    while i < bytes.len() {
        if lower[i..].starts_with("{{query") {
            if let Some(close) = closer.find(&lower, i).map(|p| p - i) {
                let query = &segment[i..i + close + 2];
                out.push('`');
                out.push_str(query);
                out.push('`');
                i = i + close + 2;
                continue;
            }
        }
        let ch_len = segment[i..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        out.push_str(&segment[i..i + ch_len]);
        i += ch_len;
    }
    out
}

fn remove_queries_case_insensitive(segment: &str) -> String {
    // ASCII-only lowering keeps byte offsets shared with the original:
    // Unicode lowering changes lengths (`İ` grows a byte) and panicked.
    let lower = segment.to_ascii_lowercase();
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(segment.len());
    let mut closer = ForwardFind::new("}}");
    let mut i = 0usize;
    while i < bytes.len() {
        if lower[i..].starts_with("{{query") {
            if let Some(close) = closer.find(&lower, i).map(|p| p - i) {
                i = i + close + 2;
                continue;
            }
        }
        let ch_len = segment[i..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        out.push_str(&segment[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// A bare heading owns the indented list that follows it, so listify it.
pub(crate) fn fix_heading_child_lists(content: &str) -> String {
    outside_markdown_fences(content, &mut |segment| {
        let lines: Vec<&str> = segment.split('\n').collect();
        lines
            .iter()
            .enumerate()
            .map(|(i, line)| {
                let is_heading = is_heading_line(line);
                let next_indented_list = lines
                    .get(i + 1)
                    .is_some_and(|next| is_indented_list_line(next));
                if is_heading && next_indented_list {
                    format!("- {line}")
                } else {
                    (*line).to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn is_heading_line(line: &str) -> bool {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    (1..=6).contains(&hashes)
        && line[hashes..]
            .chars()
            .next()
            .is_some_and(|c| c == ' ' || c == '\t')
        && !line[hashes..].trim_start_matches([' ', '\t']).is_empty()
}

fn is_indented_list_line(line: &str) -> bool {
    let has_indent = line.starts_with(['\t', ' ']);
    let rest = line.trim_start_matches(['\t', ' ']);
    let is_list = matches!(rest.chars().next(), Some('-') | Some('*') | Some('+'))
        && rest.chars().nth(1).is_some_and(|c| c == ' ' || c == '\t');
    has_indent && is_list
}

/// `{{video|youtube|tweet url}}` becomes an image-style embed.
pub(crate) fn convert_media_embeds(content: &str) -> String {
    outside_markdown_code(content, &mut |segment| {
        // ASCII-only lowering keeps byte offsets shared with `segment`.
        let lower = segment.to_ascii_lowercase();
        let bytes = segment.as_bytes();
        let mut out = String::with_capacity(segment.len());
        let mut closer = ForwardFind::new("}}");
        let mut i = 0usize;
        while i < bytes.len() {
            let rest_lower = &lower[i..];
            let keyword = ["{{video", "{{youtube", "{{tweet"]
                .iter()
                .find(|k| rest_lower.starts_with(*k))
                .copied();
            if let Some(keyword) = keyword {
                let after = i + keyword.len();
                let ws_bytes = bytes[after..]
                    .iter()
                    .take_while(|b| **b == b' ' || **b == b'\t')
                    .count();
                if ws_bytes > 0 {
                    // `}}`: the pattern's `[^}]+?` cannot cross a `}`,
                    // checked below on the argument.
                    {
                        if let Some(close2) = closer.find(&lower, after).map(|p| p - after) {
                            let arg = &segment[after + ws_bytes..after + close2];
                            let arg = arg.trim_matches([' ', '\t']);
                            if !arg.contains('}') {
                                out.push_str("![](");
                                out.push_str(arg);
                                out.push(')');
                                i = after + close2 + 2;
                                continue;
                            }
                        }
                    }
                }
            }
            let ch_len = segment[i..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(1);
            out.push_str(&segment[i..i + ch_len]);
            i += ch_len;
        }
        out
    })
}

/// Closing fences inside list items re-indent under their item.
pub(crate) fn fix_code_blocks_in_lists(content: &str) -> String {
    let lines: Vec<&str> = content.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut fence: Option<(char, usize)> = None;
    let mut fence_indent = String::new();

    for line in lines {
        match fence {
            None => {
                if let Some((marker_char, marker_len, prefix, bullet, separator)) =
                    fence_open_in_list(line)
                {
                    fence = Some((marker_char, marker_len));
                    fence_indent = match bullet {
                        Some(_) => {
                            let sep_has_tab = separator.contains('\t');
                            format!(
                                "{prefix}{}",
                                if sep_has_tab {
                                    separator.to_string()
                                } else {
                                    " ".repeat(1 + separator.len())
                                }
                            )
                        }
                        None => prefix.to_string(),
                    };
                }
                out.push(line.to_string());
            }
            Some((marker_char, marker_len)) => match fence_close_line(line) {
                Some((close_char, close_len, anchor)) => {
                    if close_char == marker_char && close_len >= marker_len {
                        fence = None;
                        if fence_indent.is_empty() {
                            out.push(line.to_string());
                        } else {
                            out.push(format!(
                                "{fence_indent}{}{}",
                                marker_char.to_string().repeat(close_len),
                                anchor
                            ));
                        }
                    } else {
                        out.push(line.to_string());
                    }
                }
                None => out.push(line.to_string()),
            },
        }
    }

    out.join("\n")
}

/// `^([ \t]*)(?:([-*+])([ \t]+))?(`{3,}(?!.*`)|~{3,})` — the fence run
/// must not be followed by another of its delimiter anywhere on the line.
fn fence_open_in_list(line: &str) -> Option<(char, usize, &str, Option<&str>, &str)> {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let prefix = &line[..indent_len];
    let rest = &line[indent_len..];
    let (bullet, separator, after_marker_start) = {
        let bytes = rest.as_bytes();
        if matches!(bytes.first(), Some(b'-') | Some(b'*') | Some(b'+')) {
            let after_bullet = &rest[1..];
            let sep_len = after_bullet.len() - after_bullet.trim_start_matches([' ', '\t']).len();
            if sep_len > 0 {
                (
                    Some(&rest[..1]),
                    &after_bullet[..sep_len],
                    &after_bullet[sep_len..],
                )
            } else {
                (None, "", rest)
            }
        } else {
            (None, "", rest)
        }
    };
    let first = after_marker_start.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let run_len = after_marker_start
        .chars()
        .take_while(|c| *c == first)
        .count();
    // `(?!.*`)`: a backtick fence whose info string holds another
    // backtick is inline code, not a fence. Tilde fences have no such
    // lookahead in the reference.
    if first == '`' && after_marker_start[run_len..].contains('`') {
        return None;
    }
    if run_len < 3 {
        return None;
    }
    Some((first, run_len, prefix, bullet, separator))
}

/// `^[ \t]*(`{3,}|~{3,})( anchor)?[ \t]*$`.
fn fence_close_line(line: &str) -> Option<(char, usize, String)> {
    let rest = line.trim_start_matches([' ', '\t']);
    let first = rest.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let run_len = rest.chars().take_while(|c| *c == first).count();
    if run_len < 3 {
        return None;
    }
    let mut after = &rest[run_len..];
    let mut anchor = String::new();
    let ws = after.len() - after.trim_start_matches([' ', '\t']).len();
    if ws > 0 {
        let body = &after[ws..];
        if let Some(after_anchor) = body.strip_prefix('^') {
            let anchor_len = after_anchor
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .count();
            if anchor_len > 0 {
                anchor = format!(" ^{}", &after_anchor[..anchor_len]);
                after = &after_anchor[anchor_len..];
            }
        }
    }
    if !after.trim_matches([' ', '\t']).is_empty() {
        return None;
    }
    Some((first, run_len, anchor))
}

/// Whether any line of the content sits inside a fenced code block.
#[allow(dead_code)]
pub(crate) fn fenced_lines(content: &str) -> Vec<bool> {
    markdown_fence_lines(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_highlights() {
        assert_eq!(
            convert_highlights("^^Important^^ note"),
            "==Important== note"
        );
        // Inline code spans keep their carets.
        assert_eq!(convert_highlights("`^^code^^`"), "`^^code^^`");
    }

    #[test]
    fn converts_numbered_lists() {
        let content = "- First\n  logseq.order-list-type:: number\n- Second\n  logseq.order-list-type:: number\n- Plain";
        assert_eq!(
            convert_numbered_lists(content),
            "1. First\n2. Second\n- Plain"
        );
    }

    #[test]
    fn converts_org_quote() {
        let out = convert_org_blocks(
            "#+BEGIN_QUOTE\nA wise quote\n#+END_QUOTE\nafter",
            &ConvertOrgBlocksOptions {
                drop_queries: false,
            },
        );
        assert_eq!(out, "> A wise quote\n\nafter");
    }

    #[test]
    fn converts_org_callout_with_title() {
        let out = convert_org_blocks(
            "#+BEGIN_WARNING\n**Watch out!**\nThis could break things.\n#+END_WARNING",
            &ConvertOrgBlocksOptions {
                drop_queries: false,
            },
        );
        assert_eq!(out, "> [!warning] Watch out!\n> This could break things.");
    }

    #[test]
    fn converts_org_src_to_fence() {
        let out = convert_org_blocks(
            "  - #+BEGIN_SRC python\n    def f():\n      x\n    #+END_SRC",
            &ConvertOrgBlocksOptions {
                drop_queries: false,
            },
        );
        assert!(out.contains("- ```python"));
        assert!(out.contains("    def f():"));
    }

    #[test]
    fn drops_queries_when_asked() {
        let out = convert_org_blocks(
            "#+BEGIN_QUERY\n{:title \"Open\"}\n#+END_QUERY\nkept",
            &ConvertOrgBlocksOptions { drop_queries: true },
        );
        assert_eq!(out, "kept");
    }

    #[test]
    fn fences_block_queries() {
        let out = convert_simple_queries(
            "- {{query (property :status doing)}}",
            &ConvertSimpleQueriesOptions { drop: false },
        );
        assert!(out.contains("```query"));
        assert!(out.contains("{{query (property :status doing)}}"));
        let out = convert_simple_queries(
            "Tracking {{query (todo TODO)}} inline",
            &ConvertSimpleQueriesOptions { drop: false },
        );
        assert_eq!(out, "Tracking `{{query (todo TODO)}}` inline");
        let out = convert_simple_queries(
            "- {{query (property :status doing)}}\nkept",
            &ConvertSimpleQueriesOptions { drop: true },
        );
        assert_eq!(out, "- \nkept");
    }

    #[test]
    fn converts_media_embeds() {
        assert_eq!(
            convert_media_embeds("{{video https://example.com/v.mp4}}"),
            "![](https://example.com/v.mp4)"
        );
        assert_eq!(
            convert_media_embeds("{{youtube https://youtu.be/x}}"),
            "![](https://youtu.be/x)"
        );
    }

    #[test]
    fn fixes_heading_child_lists() {
        assert_eq!(
            fix_heading_child_lists("# Top\n  - child"),
            "- # Top\n  - child"
        );
        assert_eq!(fix_heading_child_lists("# Top\ntext"), "# Top\ntext");
    }

    #[test]
    fn fixes_code_blocks_in_lists() {
        let content = "- code example:\n  - ```python\n    def f():\n        pass\n    ```";
        assert_eq!(fix_code_blocks_in_lists(content), content);
        // A close that left its item re-indents under the fence.
        let content = "- code:\n  - ```js\n    x\n```";
        assert_eq!(
            fix_code_blocks_in_lists(content),
            "- code:\n  - ```js\n    x\n    ```"
        );
    }

    #[test]
    fn a_code_line_starting_with_end_does_not_close_a_block() {
        let out = convert_org_blocks(
            "#+BEGIN_SRC python\nstart_time = 1\nend_time = 5\nprint(end_time)\n#+end_src",
            &ConvertOrgBlocksOptions {
                drop_queries: false,
            },
        );
        assert_eq!(
            out,
            "```python\nstart_time = 1\nend_time = 5\nprint(end_time)\n```"
        );
    }

    #[test]
    fn numbered_marker_is_found_behind_other_properties() {
        let content = "- one\n  id:: 65a00000-0000\n  logseq.order-list-type:: number\n- two\n  logseq.order-list-type:: number\n- plain\n  text\n  logseq.order-list-type:: number";
        assert_eq!(
            convert_numbered_lists(content),
            "1. one\n  id:: 65a00000-0000\n2. two\n- plain\n  text"
        );
    }
}
