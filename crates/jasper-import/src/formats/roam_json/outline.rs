//! The outline model and its two writers (port of the reference
//! `outline.ts`, plus the outline writer from the Roam converter).
//!
//! Every Roam page converts first into a tree of [`OutlineNode`]s, then
//! either stays an outline — `- ` bullets, four spaces a level — or is
//! flattened into prose, where only runs of item-shaped siblings become
//! lists and a parent's text stands on its own.

/// A block of the converted tree. `None` text omits the block while
/// retaining its children; `verbatim` content (a converted table) stands
/// at the left margin, or under its list item in flattened prose.
#[derive(Debug, Clone)]
pub(crate) struct OutlineNode {
    pub text: Option<String>,
    pub anchor: Option<String>,
    pub verbatim: Option<String>,
    pub children: Vec<OutlineNode>,
}

impl OutlineNode {
    /// A plain text block.
    pub(crate) fn text(text: Option<String>) -> Self {
        Self {
            text,
            anchor: None,
            verbatim: None,
            children: Vec::new(),
        }
    }
}

/// Indents continuation lines, including blank lines inside fenced code
/// (`withContinuation`).
pub(crate) fn with_continuation(lines: &[&str], continuation: &str) -> Vec<String> {
    let mut inside_fence = false;
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let was_inside = inside_fence;
            if line.trim_start().starts_with("```") {
                inside_fence = !inside_fence;
            }
            if index == 0 {
                return (*line).to_string();
            }
            if !line.is_empty() {
                return format!("{continuation}{line}");
            }
            if was_inside {
                continuation.to_string()
            } else {
                String::new()
            }
        })
        .collect()
}

/// Puts a block anchor on the written lines: beside the text on a
/// single-line block, on a line of its own after a multi-line one
/// (`anchorLines`).
pub(crate) fn anchor_lines(
    mut lines: Vec<String>,
    anchor: Option<&str>,
    continuation: &str,
) -> Vec<String> {
    match anchor {
        None => lines,
        Some(anchor) => {
            if lines.len() > 1 {
                lines.push(format!("{continuation}^{anchor}"));
            } else if let Some(first) = lines.first_mut() {
                first.push_str(&format!(" ^{anchor}"));
            }
            lines
        }
    }
}

fn is_heading(block: &OutlineNode) -> bool {
    block.verbatim.is_none() && block.text.as_ref().is_some_and(|t| heading_re(t))
}

/// `^#{1,6}\s+\S`
fn heading_re(text: &str) -> bool {
    let bytes = text.as_bytes();
    let hashes = bytes.iter().take_while(|b| **b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return false;
    }
    match bytes.get(hashes) {
        Some(b' ') | Some(b'\t') => text[hashes + 1..]
            .chars()
            .next()
            .is_some_and(|c| !c.is_whitespace()),
        _ => false,
    }
}

fn is_task(block: &OutlineNode) -> bool {
    block.verbatim.is_none() && block.text.as_ref().is_some_and(|t| task_re(t))
}

/// `^\[.\]\s`
fn task_re(text: &str) -> bool {
    let mut chars = text.chars();
    if chars.next() != Some('[') {
        return false;
    }
    match chars.next() {
        Some(mid) if mid != '\n' => {}
        _ => return false,
    }
    if chars.next() != Some(']') {
        return false;
    }
    match chars.next() {
        Some(c) => c.is_whitespace(),
        None => false,
    }
}

/// Two or more item-shaped siblings are a list (`isList`).
fn is_list(blocks: &[OutlineNode]) -> bool {
    blocks.len() >= 2 && blocks.iter().all(can_be_list_item)
}

fn can_be_list_item(block: &OutlineNode) -> bool {
    if block.verbatim.is_some() || block.text.is_none() || is_heading(block) {
        return false;
    }
    if is_task(block) {
        return true;
    }
    if block.children.is_empty() {
        return true;
    }
    if is_list(&block.children) {
        return true;
    }
    block.children.len() == 1 && can_be_list_item(&block.children[0])
}

/// A block whose only child is itself a childless-or-chain block — one
/// thought following another (`isChain`).
fn is_chain(block: &OutlineNode) -> bool {
    if block.children.len() != 1 {
        return false;
    }
    let child = &block.children[0];
    if child.verbatim.is_some() || child.text.is_none() || is_heading(child) || is_task(child) {
        return false;
    }
    child.children.is_empty() || is_chain(child)
}

fn text_of(block: &OutlineNode, continuation: &str) -> Vec<String> {
    let text = block.text.as_deref().unwrap_or("");
    let lines: Vec<&str> = text.split('\n').collect();
    anchor_lines(
        with_continuation(&lines, continuation),
        block.anchor.as_deref(),
        continuation,
    )
}

fn as_list(blocks: &[OutlineNode], depth: usize) -> Vec<String> {
    let indent = "    ".repeat(depth);
    let mut lines = Vec::new();

    for block in blocks {
        if let Some(verbatim) = &block.verbatim {
            // A table under an item: aligned with that item's text, between
            // blank lines, or it does not read as a table.
            let under = " ".repeat((depth * 4).saturating_sub(2));
            lines.push(String::new());
            lines.extend(
                verbatim
                    .split('\n')
                    .filter(|line| !line.is_empty())
                    .map(|line| format!("{under}{line}")),
            );
            lines.push(String::new());
            continue;
        }
        let continuation = format!("{indent}  ");
        let mut written = text_of(block, &continuation);
        let first = if written.is_empty() {
            String::new()
        } else {
            written.remove(0)
        };
        lines.push(format!("{indent}- {first}"));
        lines.extend(written);
        if !block.children.is_empty() {
            lines.extend(as_list(&block.children, depth + 1));
        }
    }
    lines
}

fn as_chain(block: &OutlineNode) -> Vec<String> {
    let mut lines = text_of(block, "");

    let mut current = block;
    while is_chain(current) {
        current = &current.children[0];
        lines.push(String::new());
        lines.extend(text_of(current, ""));
    }
    lines
}

fn as_prose(blocks: &[OutlineNode]) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();

    // A blank line between consecutive paragraphs, but not at the start.
    let separate = |lines: &mut Vec<String>| {
        if lines.last().is_some_and(|last| !last.is_empty()) {
            lines.push(String::new());
        }
    };

    let mut at = 0usize;
    while at < blocks.len() {
        let block = &blocks[at];

        if let Some(verbatim) = &block.verbatim {
            separate(&mut lines);
            lines.extend(
                verbatim
                    .split('\n')
                    .filter(|line| !line.is_empty())
                    .map(str::to_string),
            );
            at += 1;
            continue;
        }

        if block.text.is_none() {
            if !block.children.is_empty() {
                separate(&mut lines);
                lines.extend(as_prose(&block.children));
            }
            at += 1;
            continue;
        }

        if is_heading(block) {
            separate(&mut lines);
            lines.extend(text_of(block, ""));
            if !block.children.is_empty() {
                separate(&mut lines);
                if is_list(&block.children) {
                    lines.extend(as_list(&block.children, 0));
                } else {
                    lines.extend(as_prose(&block.children));
                }
            }
            at += 1;
            continue;
        }

        if is_task(block) {
            let mut run = vec![at];
            while at + 1 < blocks.len() && is_task(&blocks[at + 1]) {
                at += 1;
                run.push(at);
            }
            let tasks: Vec<OutlineNode> = run.iter().map(|i| blocks[*i].clone()).collect();
            separate(&mut lines);
            lines.extend(as_list(&tasks, 0));
            at += 1;
            continue;
        }

        if is_list(&block.children) {
            separate(&mut lines);
            lines.extend(text_of(block, ""));
            separate(&mut lines);
            lines.extend(as_list(&block.children, 0));
            at += 1;
            continue;
        }

        if is_chain(block) {
            separate(&mut lines);
            lines.extend(as_chain(block));
            at += 1;
            continue;
        }

        separate(&mut lines);
        lines.extend(text_of(block, ""));

        if !block.children.is_empty() {
            separate(&mut lines);
            lines.extend(as_prose(&block.children));
        }
        at += 1;
    }

    lines
}

/// Flattens top-level blocks as prose; only nested item-shaped runs become
/// lists (`deOutline`). Blank-line runs collapse, fences protect their
/// content, and the result is trimmed.
pub(crate) fn de_outline(blocks: &[OutlineNode]) -> String {
    let joined = as_prose(blocks).join("\n");
    crate::markdown_output::outside_markdown_fences(&joined, &mut |segment| {
        collapse_blank_runs(segment)
    })
    .trim()
    .to_string()
}

/// `\n{3,}` becomes `\n\n`.
fn collapse_blank_runs(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut blank_run = 0usize;
    for c in segment.chars() {
        if c == '\n' {
            blank_run += 1;
            if blank_run <= 2 {
                out.push(c);
            }
        } else {
            blank_run = 0;
            out.push(c);
        }
    }
    out
}

/// The outline writer (`asOutline` from the Roam converter): `- ` bullets,
/// four spaces a level, continuation lines aligned under the item text,
/// verbatim tables at the margin.
pub(crate) fn as_outline(blocks: &[OutlineNode], indent: &str) -> Vec<String> {
    let mut lines = Vec::new();

    for block in blocks {
        if let Some(verbatim) = &block.verbatim {
            lines.push(verbatim.clone());
            continue;
        }

        let Some(text) = &block.text else {
            if block.children.is_empty() {
                lines.push(String::new());
            } else {
                let deeper = format!("{indent}    ");
                lines.extend(as_outline(&block.children, &deeper));
            }
            continue;
        };

        let continuation = format!("{indent}  ");
        let parts: Vec<&str> = text.split('\n').collect();
        let mut continued = with_continuation(&parts, &continuation);
        let first = if continued.is_empty() {
            String::new()
        } else {
            continued.remove(0)
        };
        let mut written = vec![format!("{indent}- {first}")];
        written.extend(continued);
        let written = anchor_lines(written, block.anchor.as_deref(), &continuation);

        lines.push(written.join("\n"));
        let deeper = format!("{indent}    ");
        lines.extend(as_outline(&block.children, &deeper));
    }

    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(text: &str) -> OutlineNode {
        OutlineNode::text(Some(text.to_string()))
    }

    #[test]
    fn continuation_lines_indent_under_their_item() {
        let lines: Vec<&str> = "```js\none();\n\ntwo();```".split('\n').collect();
        let continued = with_continuation(&lines, "  ");
        assert_eq!(continued, vec!["```js", "  one();", "  ", "  two();```"]);
        // A blank line outside a fence stays bare.
        let lines: Vec<&str> = "one\n\nanother".split('\n').collect();
        assert_eq!(
            with_continuation(&lines, "  "),
            vec!["one", "", "  another"]
        );
    }

    #[test]
    fn anchors_sit_beside_or_beneath() {
        assert_eq!(
            anchor_lines(vec!["- text".to_string()], Some("abc"), "  "),
            vec!["- text ^abc"]
        );
        assert_eq!(
            anchor_lines(
                vec![
                    "- ```js".to_string(),
                    "  one();".to_string(),
                    "  ```".to_string()
                ],
                Some("abc"),
                "  "
            ),
            vec!["- ```js", "  one();", "  ```", "  ^abc"]
        );
    }

    #[test]
    fn collapse_and_trim() {
        let blocks = vec![block("One thought"), block("Another")];
        assert_eq!(de_outline(&blocks), "One thought\n\nAnother");
    }

    #[test]
    fn outline_writes_four_spaces_a_level() {
        let mut parent = block("Block level");
        parent.children = vec![block("testing"), {
            let mut b = block("test");
            b.children = vec![block("testing")];
            b
        }];
        assert_eq!(
            as_outline(&[parent], "").join("\n"),
            "- Block level\n    - testing\n    - test\n        - testing"
        );
    }

    #[test]
    fn a_source_empty_block_omits_its_line_but_keeps_children() {
        let mut empty = OutlineNode::text(None);
        empty.children = vec![block("kept")];
        assert_eq!(as_outline(&[empty], "").join("\n"), "    - kept");
    }

    #[test]
    fn a_table_under_a_list_item_keeps_its_rows() {
        let mut table = OutlineNode::text(Some(String::new()));
        table.verbatim = Some("\n| A | B |\n| --- | --- |\n| 1 | 2 |\n".to_string());
        let mut first = block("[ ] fill in");
        first.children = vec![table.clone(), block("after")];
        assert_eq!(
            de_outline(&[first, block("[ ] other")]),
            [
                "- [ ] fill in",
                "",
                "  | A | B |",
                "  | --- | --- |",
                "  | 1 | 2 |",
                "",
                "    - after",
                "- [ ] other",
            ]
            .join("\n")
        );
        // Deeper down it stands under the item it belongs to.
        let mut child = block("child");
        child.children = vec![table];
        let mut task = block("[ ] top");
        task.children = vec![child];
        assert_eq!(
            de_outline(&[task]),
            [
                "- [ ] top",
                "    - child",
                "",
                "      | A | B |",
                "      | --- | --- |",
                "      | 1 | 2 |",
            ]
            .join("\n")
        );
    }
}
