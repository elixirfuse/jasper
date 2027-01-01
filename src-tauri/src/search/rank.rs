//! Relevance ranking for vault search results.
//!
//! Hits are grouped per file and every file gets ONE score; files are ordered
//! by score descending (ties keep filesystem walk order, so the sort is
//! deterministic). Lines inside a file keep document order. All comparisons
//! run on `unicode_fold::fold` text, so ranking is accent/case-insensitive like
//! matching. Score components:
//!
//! | Signal                                             | Points            |
//! |----------------------------------------------------|-------------------|
//! | File name (stem) equals the joined query           | 1000              |
//! | File name starts with the joined query             | 600               |
//! | Every term occurs in the file name                 | 300               |
//! |   + per term that starts a word in the name        | +40               |
//! | Structured operator hit (tag/property/file/...)    | 200 (once)        |
//! | Heading line holding every term                    | 80 each, max 3    |
//! | Body line holding every term (term frequency)      | 10 each, max 20   |
//! | Line where every term is a whole word              | +5 each, max 20   |
//! | Proximity: best line's gap between terms           | up to +30         |
//!
//! A note whose terms are on different lines gets no points for its lines, so it
//! comes after every note that has them together.
//!
//! Name > heading > body falls out of the magnitudes; the frequency caps keep
//! one long note that repeats a word from outranking a precise title match.

use crate::unicode_fold::fold;

const NAME_EXACT: u32 = 1000;
const NAME_PREFIX: u32 = 600;
const NAME_ALL_TERMS: u32 = 300;
const NAME_WORD_START: u32 = 40;
pub(super) const OPERATOR_HIT: u32 = 200;
const HEADING_LINE: u32 = 80;
const HEADING_CAP: u32 = 3;
const BODY_LINE: u32 = 10;
const LINE_CAP: u32 = 20;
const WHOLE_WORD_LINE: u32 = 5;
const PROXIMITY_MAX: u32 = 30;
/// Slack (folded chars between terms) at which the proximity bonus hits 0.
const PROXIMITY_SLACK_ZERO: usize = 40;

/// Points for the lines that hold every term, added up one line at a time.
#[derive(Default)]
pub(super) struct LineScore {
    headings: u32,
    bodies: u32,
    whole: u32,
    best_proximity: u32,
}

impl LineScore {
    /// Count `line`, with `folded` being the same line folded.
    pub fn add(&mut self, line: &str, folded: &str, folded_terms: &[String]) {
        if is_heading(line.trim()) {
            self.headings += 1;
        } else {
            self.bodies += 1;
        }
        if self.whole < LINE_CAP
            && !folded_terms.is_empty()
            && folded_terms.iter().all(|t| contains_word(folded, t))
        {
            self.whole += 1;
        }
        if self.best_proximity < PROXIMITY_MAX {
            self.best_proximity = self.best_proximity.max(proximity(folded, folded_terms));
        }
    }

    pub fn points(&self) -> u32 {
        self.headings.min(HEADING_CAP) * HEADING_LINE
            + self.bodies.min(LINE_CAP) * BODY_LINE
            + self.whole.min(LINE_CAP) * WHOLE_WORD_LINE
            + self.best_proximity
    }
}

/// File-name component: exact > prefix > all-terms-anywhere.
pub(super) fn name_score(rel_path: &str, folded_terms: &[String]) -> u32 {
    if folded_terms.is_empty() {
        return 0;
    }
    let base = rel_path.rsplit('/').next().unwrap_or(rel_path);
    let stem = fold(base.rsplit_once('.').map_or(base, |(s, _)| s));
    let joined = folded_terms.join(" ");
    if stem == joined {
        return NAME_EXACT;
    }
    if stem.starts_with(&joined) {
        return NAME_PREFIX;
    }
    if !folded_terms.iter().all(|t| stem.contains(t.as_str())) {
        return 0;
    }
    let starts = folded_terms.iter().filter(|t| word_start(&stem, t)).count() as u32;
    NAME_ALL_TERMS + starts * NAME_WORD_START
}

/// Proximity bonus for one folded line: PROXIMITY_MAX when the terms sit
/// back to back, decaying linearly to 0 at PROXIMITY_SLACK_ZERO chars of gap.
/// Uses each term's first occurrence (cheap, no window search). Single-term
/// queries get no bonus: there is no gap to measure.
fn proximity(line: &str, folded_terms: &[String]) -> u32 {
    if folded_terms.len() < 2 {
        return 0;
    }
    let mut lo = usize::MAX;
    let mut hi = 0usize;
    let mut total = 0usize;
    for t in folded_terms {
        let Some(i) = line.find(t.as_str()) else {
            return 0;
        };
        lo = lo.min(i);
        hi = hi.max(i + t.len());
        total += t.len();
    }
    // Separators between n terms are not "gap"; neither is overlap.
    let slack = (hi - lo).saturating_sub(total + folded_terms.len() - 1);
    let slack = slack.min(PROXIMITY_SLACK_ZERO);
    PROXIMITY_MAX * (PROXIMITY_SLACK_ZERO - slack) as u32 / PROXIMITY_SLACK_ZERO as u32
}

/// ATX heading check on a trimmed snippet (`# Title`, not `#tag`).
fn is_heading(snippet: &str) -> bool {
    let hashes = snippet.chars().take_while(|&c| c == '#').count();
    (1..=6).contains(&hashes) && matches!(snippet[hashes..].chars().next(), None | Some(' ' | '\t'))
}

/// `needle` occurs in `hay` at a word start (start of string or after a
/// non-alphanumeric char).
fn word_start(hay: &str, needle: &str) -> bool {
    hay.match_indices(needle).any(|(i, _)| {
        hay[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
    })
}

/// `hay` contains `needle` delimited by non-alphanumeric boundaries.
fn contains_word(hay: &str, needle: &str) -> bool {
    hay.match_indices(needle).any(|(i, m)| {
        let before = hay[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after = hay[i + m.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        before && after
    })
}

#[cfg(test)]
mod tests {
    use super::super::engine::SearchHit;
    use super::*;

    fn score_file(rel_path: &str, hits: &[SearchHit], folded_terms: &[String]) -> u32 {
        let mut lines = LineScore::default();
        let (content, other): (Vec<_>, Vec<_>) =
            hits.iter().partition(|h| h.matched_operator == "content");
        for h in content {
            lines.add(&h.snippet, &fold(&h.snippet), folded_terms);
        }
        let operator = if other.is_empty() { 0 } else { OPERATOR_HIT };
        name_score(rel_path, folded_terms) + operator + lines.points()
    }

    fn hit(path: &str, snippet: &str, op: &str) -> SearchHit {
        SearchHit {
            rel_path: path.into(),
            line_no: 1,
            snippet: snippet.into(),
            matched_operator: op.into(),
            score: 0,
            mtime: 0,
        }
    }

    fn terms(q: &[&str]) -> Vec<String> {
        q.iter().map(|t| fold(t)).collect()
    }

    #[test]
    fn exact_name_beats_prefix_beats_contains() {
        let t = terms(&["project"]);
        let exact = score_file("a/Project.md", &[], &t);
        let prefix = score_file("a/Projects list.md", &[], &t);
        let inside = score_file("a/My project.md", &[], &t);
        let none = score_file("a/Other.md", &[], &t);
        assert!(
            exact > prefix && prefix > inside && inside > none,
            "{exact} {prefix} {inside} {none}"
        );
        assert_eq!(none, 0);
    }

    #[test]
    fn name_match_is_accent_folded() {
        assert_eq!(score_file("Café.md", &[], &terms(&["cafe"])), NAME_EXACT);
        assert_eq!(
            score_file("Straße.md", &[], &terms(&["strasse"])),
            NAME_EXACT
        );
    }

    #[test]
    fn heading_beats_body() {
        let t = terms(&["rust"]);
        let heading = score_file("x.md", &[hit("x.md", "## Rust notes", "content")], &t);
        let body = score_file("y.md", &[hit("y.md", "we like rust here", "content")], &t);
        assert!(heading > body, "{heading} vs {body}");
    }

    #[test]
    fn frequency_counts_but_saturates() {
        let t = terms(&["alpha"]);
        let one = score_file("a.md", &[hit("a.md", "alpha", "content")], &t);
        let many: Vec<_> = (0..50).map(|_| hit("b.md", "alpha", "content")).collect();
        let lots = score_file("b.md", &many, &t);
        assert!(lots > one);
        // 50 body lines must still lose to a file named after the query.
        assert!(score_file("alpha.md", &[], &t) > lots);
    }

    #[test]
    fn closer_terms_score_higher() {
        let t = terms(&["red", "apple"]);
        let near = score_file("a.md", &[hit("a.md", "a red apple", "content")], &t);
        let far = score_file(
            "b.md",
            &[hit(
                "b.md",
                "red is a colour, and later on we eat an apple",
                "content",
            )],
            &t,
        );
        assert!(near > far, "{near} vs {far}");
    }

    #[test]
    fn whole_word_beats_substring() {
        let t = terms(&["cat"]);
        let word = score_file("a.md", &[hit("a.md", "the cat sat", "content")], &t);
        let sub = score_file("b.md", &[hit("b.md", "concatenate", "content")], &t);
        assert!(word > sub);
    }

    #[test]
    fn operator_hits_rank_above_single_body_line() {
        let t: Vec<String> = vec![];
        let tag = score_file("a.md", &[hit("a.md", "#rust", "tag")], &t);
        let body = score_file("b.md", &[hit("b.md", "text", "content")], &t);
        assert!(tag > body);
    }
}
