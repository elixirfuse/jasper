//! Whitespace normalization: empty bullets with nothing beneath them
//! drop, non-breaking spaces and trailing blanks are cleaned (port of
//! `normalize.ts`).

use crate::markdown_output::{next_non_blank_line, outside_markdown_fences};

/// `^\s*-\s*$`
fn is_empty_bullet(line: &str) -> bool {
    line.trim_matches([' ', '\t']) == "-"
}

fn normalize_whitespace_segment(content: &str) -> String {
    let lines: Vec<&str> = content.split('\n').collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    for (index, line) in lines.iter().enumerate() {
        if is_empty_bullet(line) {
            let parent_indent = line.len() - line.trim_start_matches([' ', '\t']).len();
            let keep = next_non_blank_line(&lines, index + 1)
                .map(|next| match next.trim_start_matches([' ', '\t']) {
                    rest if rest.starts_with('-')
                        || rest.starts_with('*')
                        || rest.starts_with('+') =>
                    {
                        let child_indent = next.len() - rest.len();
                        child_indent > parent_indent
                    }
                    _ => false,
                })
                .unwrap_or(false);
            if !keep {
                continue;
            }
        }
        out.push(line);
    }
    out.iter()
        .map(|line| {
            line.replace('\u{00A0}', " ")
                .trim_end_matches([' ', '\t'])
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn normalize_whitespace(content: &str) -> String {
    outside_markdown_fences(content, &mut |segment| {
        normalize_whitespace_segment(segment)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_empty_bullets_without_children() {
        assert_eq!(normalize_whitespace("- one\n-\n- two"), "- one\n- two");
        // An empty bullet whose next sibling sits at the same indent
        // has no child beneath it and drops.
        assert_eq!(
            normalize_whitespace("- one\n  -\n  - two"),
            "- one\n  - two"
        );
    }

    #[test]
    fn keeps_empty_bullets_with_children() {
        let content = "- parent\n  -\n    - child";
        assert_eq!(normalize_whitespace(content), content);
    }

    #[test]
    fn cleans_spaces() {
        assert_eq!(normalize_whitespace("text\u{00A0}more  \n"), "text more\n");
    }

    #[test]
    fn fenced_content_untouched() {
        let content = "```\n-\n```";
        assert_eq!(normalize_whitespace(content), content);
    }
}
