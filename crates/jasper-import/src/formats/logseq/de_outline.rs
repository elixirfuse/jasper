//! De-outlining: Logseq's everything-is-a-bullet tree becomes plain
//! markdown with headings, paragraphs, and genuine lists (port of
//! `de-outline.ts`).

use crate::markdown_output::{markdown_fence_lines, outside_markdown_fences};

fn is_block_anchor_line(line: &str) -> bool {
    // `^\^[A-Za-z0-9_-]+$`
    let rest = line.strip_prefix('^').unwrap_or(line);
    !rest.is_empty()
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Deepest outline nesting kept as structure (see `parse_outline`).
const MAX_OUTLINE_DEPTH: usize = 64;

#[derive(Debug, Clone)]
struct OutlineNode {
    content: String,
    children: Vec<OutlineNode>,
}

/// `(\s*)- (.*)$`
fn parse_bullet(line: &str) -> Option<(usize, String)> {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let rest = line[indent_len..].strip_prefix("- ")?;
    Some((indent_len, rest.to_string()))
}

/// Parse the outline into a tree; non-bullet lines stay as top-level
/// content nodes.
fn parse_outline(content: &str) -> Vec<OutlineNode> {
    let lines: Vec<&str> = content.split('\n').collect();
    let fenced = markdown_fence_lines(content);

    #[derive(Default)]
    struct ArenaNode {
        content: String,
        children: Vec<usize>,
    }
    let mut arena: Vec<ArenaNode> = Vec::new();
    // Each frame is the arena index of an open node; the sentinel
    // `usize::MAX` is the root.
    const ROOT: usize = usize::MAX;
    let mut stack: Vec<(usize, usize)> = vec![(ROOT, 0)]; // (arena index, indent); indent unused for root
    let mut roots: Vec<usize> = Vec::new();

    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];

        let Some((indent, first_line_content)) = parse_bullet(line) else {
            // Preserve source content outside the outline as top-level
            // nodes.
            let mut raw_lines: Vec<&str> = vec![line];
            let mut j = i + 1;
            while j < lines.len() && parse_bullet(lines[j]).is_none() {
                raw_lines.push(lines[j]);
                j += 1;
            }
            if raw_lines.iter().any(|raw| !raw.trim().is_empty()) {
                let index = arena.len();
                arena.push(ArenaNode {
                    content: raw_lines.join("\n"),
                    children: Vec::new(),
                });
                roots.push(index);
            }
            stack.truncate(1);
            i = j;
            continue;
        };

        let mut raw_lines: Vec<String> = vec![line.to_string()];
        let continuation_indent = indent + 2;

        let mut in_code_block = fenced[i];

        let mut j = i + 1;
        while j < lines.len() {
            let next_line = lines[j];

            if in_code_block {
                raw_lines.push(next_line.to_string());
                j += 1;
                in_code_block = j < fenced.len() && fenced[j];
                continue;
            }

            if parse_bullet(next_line).is_some() {
                break;
            }

            let next_indent = next_line.len() - next_line.trim_start_matches([' ', '\t']).len();
            if next_line.trim().is_empty() || next_indent >= continuation_indent {
                raw_lines.push(next_line.to_string());
                j += 1;
                in_code_block = fenced[j - 1] && j < fenced.len() && fenced[j];
            } else {
                break;
            }
        }

        let mut full_content = first_line_content;
        // Use the source prefix rather than counting columns so tabs
        // survive.
        let continuation_prefix: String = if raw_lines.len() > 1 {
            raw_lines[1]
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect()
        } else {
            String::new()
        };
        for raw_line in raw_lines.iter().skip(1) {
            let stripped = if raw_line.trim().is_empty() {
                String::new()
            } else if !continuation_prefix.is_empty() && raw_line.starts_with(&continuation_prefix)
            {
                raw_line[continuation_prefix.len()..].to_string()
            } else {
                let leading_ws = raw_line
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .count();
                raw_line[leading_ws.min(continuation_indent)..].to_string()
            };
            full_content.push('\n');
            full_content.push_str(&stripped);
        }

        let node_index = arena.len();
        arena.push(ArenaNode {
            content: full_content,
            children: Vec::new(),
        });

        while stack.len() > 1 && stack.last().unwrap().1 >= indent {
            stack.pop();
        }
        // Every pass over the tree (build, list checks, serialize, drop)
        // recurses once per level, and a hostile graph can indent one
        // column deeper per line: past the cap a bullet becomes a sibling
        // of the deepest open node, so its text survives but the stack
        // stays bounded.
        if stack.len() > MAX_OUTLINE_DEPTH {
            stack.pop();
        }
        if stack.len() == 1 {
            roots.push(node_index);
        } else {
            arena[stack.last().unwrap().0].children.push(node_index);
        }
        stack.push((node_index, indent));

        i = j;
    }

    fn build(arena: &[ArenaNode], index: usize) -> OutlineNode {
        let node = &arena[index];
        OutlineNode {
            content: node.content.clone(),
            children: node.children.iter().map(|c| build(arena, *c)).collect(),
        }
    }
    roots.iter().map(|r| build(&arena, *r)).collect()
}

fn is_heading(content: &str) -> bool {
    let first = content.split('\n').next().unwrap_or(content);
    let hashes = first.chars().take_while(|c| *c == '#').count();
    (1..=6).contains(&hashes)
        && first[hashes..]
            .chars()
            .next()
            .is_some_and(|c| c == ' ' || c == '\t')
        && !first[hashes..].trim_start_matches([' ', '\t']).is_empty()
}

fn is_task(content: &str) -> bool {
    // `^\[.\]\s`
    let bytes = content.as_bytes();
    content.starts_with('[')
        && bytes.len() >= 4
        && bytes[2] == b']'
        && (bytes[3] == b' ' || bytes[3] == b'\t')
}

fn is_genuine_list(nodes: &[OutlineNode]) -> bool {
    nodes.len() >= 2 && nodes.iter().all(is_list_compatible)
}

fn is_list_compatible(node: &OutlineNode) -> bool {
    if is_heading(&node.content) {
        return false;
    }
    if is_task(&node.content) {
        return true;
    }
    if node.children.is_empty() {
        return true;
    }
    if node.children.len() >= 2 && is_genuine_list(&node.children) {
        return true;
    }
    if node.children.len() == 1 && is_list_compatible(&node.children[0]) {
        return true;
    }
    false
}

fn should_collapse_chain(node: &OutlineNode) -> bool {
    if node.children.len() != 1 {
        return false;
    }
    let child = &node.children[0];
    if is_heading(&child.content) || is_task(&child.content) {
        return false;
    }
    if is_genuine_list(&node.children) {
        return false;
    }
    if child.children.is_empty() {
        return true;
    }
    should_collapse_chain(child)
}

fn serialize_list(nodes: &[OutlineNode], depth: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let indent = "  ".repeat(depth);

    for node in nodes {
        let content_lines: Vec<&str> = node.content.split('\n').collect();
        lines.push(format!("{indent}- {}", content_lines[0]));
        for c_line in content_lines.iter().skip(1) {
            lines.push(if c_line.is_empty() {
                String::new()
            } else {
                format!("{indent}  {c_line}")
            });
        }
        if !node.children.is_empty() {
            lines.extend(serialize_list(&node.children, depth + 1));
        }
    }

    lines
}

/// The reference's separator: a blank line goes in when the output is
/// non-empty and does not already end with one.
fn push_separated(output: &mut Vec<String>, lines: Vec<String>) {
    if !lines.is_empty() && !output.is_empty() && output.last().is_some_and(|l| !l.is_empty()) {
        output.push(String::new());
    }
    output.extend(lines);
}

fn serialize_top_level(nodes: &[OutlineNode]) -> Vec<String> {
    let mut output: Vec<String> = Vec::new();

    for node in nodes {
        let content = &node.content;

        if is_heading(content) {
            push_separated(&mut output, serialize_heading_node(node));
        } else if is_task(content) {
            let mut lines = Vec::new();
            let content_lines: Vec<&str> = content.split('\n').collect();
            lines.push(format!("- {}", content_lines[0]));
            for c_line in content_lines.iter().skip(1) {
                lines.push(if c_line.is_empty() {
                    String::new()
                } else {
                    format!("  {c_line}")
                });
            }
            if !node.children.is_empty() {
                lines.extend(serialize_list(&node.children, 1));
            }
            push_separated(&mut output, lines);
        } else if !node.children.is_empty() && is_genuine_list(&node.children) {
            push_separated(
                &mut output,
                content.split('\n').map(str::to_string).collect(),
            );
            output.push(String::new());
            output.extend(serialize_list(&node.children, 0));
        } else if should_collapse_chain(node) {
            push_separated(
                &mut output,
                collapse_chain(node)
                    .split('\n')
                    .map(str::to_string)
                    .collect(),
            );
        } else if !node.children.is_empty() {
            push_separated(
                &mut output,
                content.split('\n').map(str::to_string).collect(),
            );
            output.push(String::new());
            output.extend(serialize_body_under_heading(&node.children));
        } else {
            push_separated(
                &mut output,
                content.split('\n').map(str::to_string).collect(),
            );
        }
    }

    output
}

/// A heading node renders its heading lines, blank-separated from its
/// body; an anchor must stay adjacent to its heading.
fn serialize_heading_node(node: &OutlineNode) -> Vec<String> {
    let mut output: Vec<String> = Vec::new();
    let heading_lines: Vec<&str> = node.content.split('\n').collect();
    output.push(heading_lines[0].to_string());
    if heading_lines.len() > 1 {
        let non_blank_conts: Vec<&str> = heading_lines[1..]
            .iter()
            .filter(|l| !l.trim().is_empty())
            .copied()
            .collect();
        let is_just_anchors =
            !non_blank_conts.is_empty() && non_blank_conts.iter().all(|l| is_block_anchor_line(l));
        if !is_just_anchors {
            output.push(String::new());
        }
        output.extend(heading_lines[1..].iter().map(|l| l.to_string()));
    }
    if !node.children.is_empty() {
        output.push(String::new());
        output.extend(serialize_body_under_heading(&node.children));
    }
    output
}

fn collapse_chain(node: &OutlineNode) -> String {
    let mut result = node.content.clone();
    let mut current = node;
    while current.children.len() == 1
        && !is_heading(&current.children[0].content)
        && !is_task(&current.children[0].content)
    {
        let child = &current.children[0];
        result.push('\n');
        result.push_str(&child.content);
        current = child;
    }
    if !current.children.is_empty() {
        result.push_str("\n\n");
        if is_genuine_list(&current.children) {
            result.push_str(&serialize_list(&current.children, 0).join("\n"));
        } else {
            result.push_str(&serialize_body_under_heading(&current.children).join("\n"));
        }
    }
    result
}

fn serialize_body_under_heading(nodes: &[OutlineNode]) -> Vec<String> {
    let mut output: Vec<String> = Vec::new();

    if nodes.len() >= 2 && nodes.iter().all(|n| is_task(&n.content)) {
        output.extend(serialize_list(nodes, 0));
        return output;
    }

    let mut i = 0usize;
    while i < nodes.len() {
        let node = &nodes[i];
        let content = &node.content;

        if is_heading(content) {
            push_separated(&mut output, serialize_heading_node(node));
        } else if is_task(content) {
            let mut task_group: Vec<OutlineNode> = vec![node.clone()];
            while i + 1 < nodes.len() && is_task(&nodes[i + 1].content) {
                i += 1;
                task_group.push(nodes[i].clone());
            }
            push_separated(&mut output, serialize_list(&task_group, 0));
        } else if !node.children.is_empty() && is_genuine_list(&node.children) {
            push_separated(
                &mut output,
                content.split('\n').map(str::to_string).collect(),
            );
            output.push(String::new());
            output.extend(serialize_list(&node.children, 0));
        } else if should_collapse_chain(node) {
            push_separated(
                &mut output,
                collapse_chain(node)
                    .split('\n')
                    .map(str::to_string)
                    .collect(),
            );
        } else if !node.children.is_empty() {
            push_separated(
                &mut output,
                content.split('\n').map(str::to_string).collect(),
            );
            output.push(String::new());
            output.extend(serialize_body_under_heading(&node.children));
        } else {
            push_separated(
                &mut output,
                content.split('\n').map(str::to_string).collect(),
            );
        }
        i += 1;
    }

    output
}

/// Collapse runs of blank lines to one empty line (`\n{3,}` → `\n\n`).
fn collapse_blank_runs(segment: &str) -> String {
    let lines: Vec<&str> = segment.split('\n').collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    let mut blank_run = 0usize;
    for line in lines {
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run >= 2 {
                continue;
            }
        } else {
            blank_run = 0;
        }
        out.push(line);
    }
    out.join("\n")
}

pub(crate) fn de_outline(content: &str) -> String {
    if content.trim().is_empty() {
        return content.to_string();
    }
    // A quick bullet check before the parse (`^\s*- ` anywhere).
    if !content
        .split('\n')
        .any(|line| line.trim_start_matches([' ', '\t']).starts_with("- "))
    {
        return content.to_string();
    }

    let nodes = parse_outline(content);
    if nodes.is_empty() {
        return content.to_string();
    }

    let lines = serialize_top_level(&nodes);
    let joined = lines.join("\n");
    let mut result = outside_markdown_fences(&joined, &mut |segment| collapse_blank_runs(segment));
    result = result.trim_end_matches(['\n', ' ', '\t', '\r']).to_string();
    if content.ends_with('\n') {
        result.push('\n');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flattens_a_list_over_its_children() {
        let content = "- Parent\n\t- Child A\n\t- Child B";
        // The parent line becomes prose; the genuine list beneath it
        // keeps its bullets.
        assert_eq!(de_outline(content), "Parent\n\n- Child A\n- Child B");
    }

    #[test]
    fn heading_at_top_flattens_to_heading() {
        assert_eq!(de_outline("- # Page heading"), "# Page heading");
        // Children become body under the heading.
        let content = "- # Page heading\n\t- Detail";
        assert_eq!(de_outline(content), "# Page heading\n\nDetail");
    }

    #[test]
    fn non_outline_content_stays() {
        assert_eq!(de_outline("plain text"), "plain text");
        assert_eq!(de_outline(""), "");
    }

    #[test]
    fn task_list_survives() {
        let content = "- [ ] one\n\t- [ ] two";
        assert_eq!(de_outline(content), "- [ ] one\n  - [ ] two");
    }

    #[test]
    fn blank_runs_collapse() {
        let content = "- a\n\t- b\n\t\t- c";
        let out = de_outline(content);
        assert!(!out.contains("\n\n\n"));
    }

    #[test]
    fn single_chain_collapses_into_one_block() {
        let content = "- first\n\t- second";
        assert_eq!(de_outline(content), "first\nsecond");
    }
}
