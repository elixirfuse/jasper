/// Result of a reverse-history search (EH-0011): which history entry
/// matched and where the substring match falls within it, so the caller
/// can highlight just the matched span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryMatch {
    /// Index into the session's history (0 = oldest entry).
    pub index: usize,
    /// The full text of the matched history line.
    pub line: String,
    /// Char offset where `query` starts within `line`.
    pub start: usize,
    /// Char offset just past the match within `line`.
    pub end: usize,
}

/// Reverse incremental search (Ctrl+R, EH-0011 §4): scan `history`
/// most-recent-first for a substring match of `query`, returning the match
/// location for highlighting. An empty `query` matches nothing — Ctrl+R
/// with no typed text yet should show "no match" rather than the entire
/// most-recent entry, matching the shell convention that an empty search
/// is not a wildcard.
pub fn history_search(history: &[String], query: &str) -> Option<HistoryMatch> {
    history_search_before(history, query, history.len())
}

/// Like [`history_search`], but only considers entries with index strictly
/// less than `before`. Lets a repeated Ctrl+R "step" to the next older
/// match instead of re-finding the one already on screen.
pub(super) fn history_search_before(
    history: &[String],
    query: &str,
    before: usize,
) -> Option<HistoryMatch> {
    if query.is_empty() {
        return None;
    }
    // Most-recent-first: history is pushed oldest-to-newest, so scan it
    // in reverse and return on the first (i.e. most recent) hit.
    for (index, line) in history.iter().enumerate().take(before).rev() {
        if let Some(byte_start) = line.find(query) {
            // `find` returns a byte offset; convert to a char offset so
            // the result is safe to use with `LineBuffer`/`slice`, which
            // index by char, not byte (multi-byte UTF-8 would otherwise
            // panic or misalign the highlight span).
            let start = line[..byte_start].chars().count();
            let end = start + query.chars().count();
            return Some(HistoryMatch {
                index,
                line: line.clone(),
                start,
                end,
            });
        }
    }
    None
}

/// Active reverse-history-search state (EH-0011 §4): the query typed since
/// Ctrl+R was pressed, and how far back into history the next match search
/// is allowed to look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SearchState {
    pub(super) query: String,
    /// History indices strictly before this are eligible for the next
    /// match. Reset to the full history length whenever the query changes
    /// (a fresh search should always prefer the most recent match again);
    /// pulled back to the last match's index by a repeated Ctrl+R so that
    /// press steps to the next *older* match instead of re-finding the
    /// same one.
    pub(super) upper_bound: usize,
}
