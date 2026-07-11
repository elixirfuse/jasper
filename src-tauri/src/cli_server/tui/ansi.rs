//! Pure ANSI escape-sequence builders. No terminal-capability detection
//! (e.g. terminfo) — these target the common VT100/xterm subset every
//! terminal Jasper is likely to run in supports, matching the rest of the
//! codebase's "keep it simple, no extra dependency" stance.

/// Clear the entire current line and return the cursor to column 0.
pub const CLEAR_LINE: &str = "\r\x1b[2K";

/// Move the cursor to 1-based column `col` on the current line.
pub fn cursor_to_col(col: usize) -> String {
    format!("\x1b[{}G", col + 1)
}

/// Wrap `text` in the given SGR (Select Graphic Rendition) color code
/// (e.g. `31` for red, `32` for green) and reset afterward.
pub fn color(code: u8, text: &str) -> String {
    format!("\x1b[{code}m{text}\x1b[0m")
}

/// Render a full prompt line: clear the line, write `prompt` and the
/// buffer contents, then position the cursor to match the buffer's
/// logical cursor. This is the single string the daemon writes to the
/// socket after every [`super::SessionEvent::Redraw`].
pub fn render_line(prompt: &str, buffer: &super::LineBuffer) -> String {
    let col = prompt.chars().count() + buffer.cursor();
    format!(
        "{CLEAR_LINE}{prompt}{}{}",
        buffer.as_str(),
        cursor_to_col(col)
    )
}

/// Render the reverse-history-search line (Ctrl+R, EH-0011 §4): a
/// bash-style `(reverse-i-search)` prompt with the typed query, followed
/// by the matched history line (if any) with the matched substring
/// highlighted in yellow (SGR 33). Callers should write this instead of
/// [`render_line`] whenever [`super::TuiSession::is_searching`] is true.
pub fn render_search_line(query: &str, matched: Option<&super::HistoryMatch>) -> String {
    let body = match matched {
        Some(m) => {
            let before: String = m.line.chars().take(m.start).collect();
            let hit: String = m.line.chars().skip(m.start).take(m.end - m.start).collect();
            let after: String = m.line.chars().skip(m.end).collect();
            format!("{before}{}{after}", color(33, &hit))
        }
        None => String::new(),
    };
    format!("{CLEAR_LINE}(reverse-i-search)`{query}': {body}")
}
