//! Accent-insensitive fuzzy matching for quick-switcher style pickers.
//!
//! Port of `src/js/ui/modals_switcher.js` `_fuzzyScore`/`_fuzzyFilter`, folded
//! with `jasper_core::unicode_fold::fold` (the same table `text_fold.js`
//! mirrors). Kept pure so the webview can reach it via a future `wasm` build
//! (an `invoke` per keystroke costs as much as the scoring) and the native
//! `jasper-gpu` frontend can call it directly.

use jasper_core::unicode_fold::fold;

/// A candidate list folded once, so each keystroke only folds the query.
pub struct FoldedIndex {
    items: Vec<Vec<char>>,
}

impl FoldedIndex {
    pub fn new<S: AsRef<str>>(texts: &[S]) -> Self {
        Self {
            items: texts
                .iter()
                .map(|t| fold(t.as_ref()).chars().collect())
                .collect(),
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Indices of matching items, best first, stable on ties, at most `limit`.
    /// An empty query returns the first `limit` items in input order.
    pub fn rank(&self, query: &str, limit: usize) -> Vec<usize> {
        let q = fold_query(query);
        if q.is_empty() {
            return (0..self.items.len().min(limit)).collect();
        }
        let mut hits: Vec<(usize, f64)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, t)| score_folded(&q, t).map(|s| (i, s)))
            .collect();
        // sort_by is stable, so equal scores keep input order (JS `a.i - b.i`).
        hits.sort_by(|a, b| b.1.total_cmp(&a.1));
        hits.into_iter().take(limit).map(|(i, _)| i).collect()
    }
}

/// Score `text` against `query`; `None` = no match, higher is better.
pub fn score(query: &str, text: &str) -> Option<f64> {
    let q = fold_query(query);
    if q.is_empty() {
        return Some(0.0);
    }
    let t: Vec<char> = fold(text).chars().collect();
    score_folded(&q, &t)
}

fn fold_query(query: &str) -> Vec<char> {
    fold(query).chars().filter(|c| !c.is_whitespace()).collect()
}

fn is_boundary(t: &[char], at: usize) -> bool {
    at == 0 || !matches!(t[at - 1], 'a'..='z' | '0'..='9')
}

fn find_from(t: &[char], needle: char, from: usize) -> Option<usize> {
    t.get(from..)?
        .iter()
        .position(|&c| c == needle)
        .map(|p| p + from)
}

fn find_sub(t: &[char], q: &[char]) -> Option<usize> {
    if q.len() > t.len() {
        return None;
    }
    (0..=t.len() - q.len()).find(|&i| t[i..i + q.len()] == *q)
}

/// Rewards a substring hit, consecutive runs, and matches at word starts.
/// Constants match the JS original so ranking does not shift when callers move.
fn score_folded(q: &[char], t: &[char]) -> Option<f64> {
    if q.is_empty() {
        return Some(0.0);
    }
    if let Some(sub) = find_sub(t, q) {
        let boundary = if is_boundary(t, sub) { 200.0 } else { 0.0 };
        return Some(1000.0 + boundary - sub as f64 - (t.len() - q.len()) as f64 * 0.1);
    }
    let (mut total, mut ti, mut run) = (0.0, 0usize, 0u32);
    for &qc in q {
        let found = find_from(t, qc, ti)?;
        run = if found == ti { run + 1 } else { 0 };
        let boundary = if is_boundary(t, found) { 8.0 } else { 0.0 };
        total += 1.0 + f64::from(run) * 5.0 + boundary - (found - ti) as f64 * 0.2;
        ti = found + 1;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substring_beats_subsequence_and_boundary_wins() {
        let s_word = score("note", "my note.md").unwrap();
        let s_mid = score("note", "denote.md").unwrap();
        let s_seq = score("nte", "note.md").unwrap();
        assert!(s_word > s_mid, "{s_word} vs {s_mid}");
        assert!(s_mid > s_seq);
    }

    #[test]
    fn no_match_and_empty_query() {
        assert_eq!(score("xyz", "note.md"), None);
        assert_eq!(score("  ", "note.md"), Some(0.0));
    }

    #[test]
    fn folds_accents_and_ignores_query_spaces() {
        assert!(score("cafe", "Café notes.md").is_some());
        assert!(score("lodz", "Łódź trip.md").is_some());
        assert!(score("strasse", "Straße.md").is_some());
        assert!(score("my note", "mynote.md").unwrap() >= 1000.0);
    }

    #[test]
    fn matches_js_reference_values() {
        // Computed by running the JS _fuzzyScore at HEAD under node.
        for (q, t, want) in [
            ("note", "note.md", 1199.7),
            ("nt", "note.md", 14.8),
            ("note", "my note.md", 1196.4),
            ("note", "denote.md", 997.5),
            ("nte", "note.md", 20.8),
        ] {
            let got = score(q, t).unwrap();
            assert!((got - want).abs() < 1e-9, "{q}/{t}: {got} vs {want}");
        }
    }

    #[test]
    fn rank_is_stable_and_limited() {
        let idx = FoldedIndex::new(&["b/note.md", "a/note.md", "zzz.md", "notes.md"]);
        assert_eq!(idx.len(), 4);
        let r = idx.rank("note", 10);
        assert_eq!(r[..2], [3, 0]);
        assert!(!r.contains(&2));
        assert_eq!(idx.rank("note", 1).len(), 1);
        assert_eq!(idx.rank("", 2), vec![0, 1]);
    }

    #[test]
    fn multibyte_text_does_not_panic() {
        let idx = FoldedIndex::new(&["日本語.md", "🎉 party.md"]);
        assert_eq!(idx.rank("party", 5), vec![1]);
        assert_eq!(idx.rank("日本", 5), vec![0]);
    }
}
