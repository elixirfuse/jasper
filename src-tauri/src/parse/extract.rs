use crate::parse::DocMeta;

/// Extract `[[wikilinks]]` and `#tags` from `markdown`.
///
/// Raw-string scanning with a simple state machine that skips fenced code
/// blocks and inline code spans. This avoids a pulldown-cmark limitation
/// where `[[X]]` is split into multiple single-character Text events,
/// making substring search impossible on individual events.
///
/// Wikilinks inside code (backtick spans or fenced blocks) are silently
/// ignored, matching Obsidian-compatible behaviour.
pub fn extract(markdown: &str) -> DocMeta {
    let mut wikilinks = Vec::new();
    let mut tags = Vec::new();

    // Scan raw bytes; we track whether we are inside a code context.
    // State: Normal | InlineCode (single backtick) | FencedCode
    let mut in_inline_code = false;
    let mut in_fenced_code = false;
    let bytes = markdown.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        // Fenced code blocks: ``` or ~~~
        if !in_inline_code
            && i + 2 < len
            && ((bytes[i] == b'`' && bytes[i + 1] == b'`' && bytes[i + 2] == b'`')
                || (bytes[i] == b'~' && bytes[i + 1] == b'~' && bytes[i + 2] == b'~'))
        {
            let fence_char = bytes[i];
            in_fenced_code = !in_fenced_code;
            i += 3;
            // Skip to end of fence opener line if opening.
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            // If closing, just move past it.
            // If opening, scan for closing fence.
            if in_fenced_code {
                // Already set in_fenced_code = true; skip until closing fence.
                while i < len {
                    // Look for fence_char*3 at line start.
                    if bytes[i] == b'\n' {
                        i += 1;
                        if i + 2 < len
                            && bytes[i] == fence_char
                            && bytes[i + 1] == fence_char
                            && bytes[i + 2] == fence_char
                        {
                            // Closing fence found.
                            in_fenced_code = false;
                            i += 3;
                            while i < len && bytes[i] != b'\n' {
                                i += 1;
                            }
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            continue;
        }

        // Skip if we're inside a fenced block.
        if in_fenced_code {
            i += 1;
            continue;
        }

        // Inline code span: single backtick.
        if bytes[i] == b'`' {
            in_inline_code = !in_inline_code;
            i += 1;
            continue;
        }

        // Skip if inside inline code.
        if in_inline_code {
            i += 1;
            continue;
        }

        // [[wikilink]] detection.
        if i + 1 < len && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let start = i + 2;
            if let Some(rel) = markdown[start..].find("]]") {
                let inner = &markdown[start..start + rel];
                // Strip alias (after |).
                let target = if let Some(pipe) = inner.find('|') {
                    &inner[..pipe]
                } else {
                    inner
                };
                let target = target.trim();
                if !target.is_empty() {
                    wikilinks.push(target.to_owned());
                }
                i = start + rel + 2;
                continue;
            }
        }

        // #tag detection: '#' followed by word chars.
        if bytes[i] == b'#' {
            let rest = &markdown[i + 1..];
            let tag: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if !tag.is_empty() {
                tags.push(tag);
            }
        }

        i += 1;
    }

    DocMeta { wikilinks, tags }
}
