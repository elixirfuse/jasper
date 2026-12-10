//! Memoized forward search for the hand-rolled markup scanners.
//!
//! The scanners walk a note byte by byte and, at every opener (`[[`, `[`,
//! `{{query`), search the rest of the note for its closer. With many
//! unclosed openers each search rescans to the end, so a note of `[[`
//! repeated 20,000 times took 0.3 to 2 s per pass. [`ForwardFind`]
//! remembers what earlier scans proved, so a later search that starts
//! inside an already-scanned region answers without rescanning.

/// A forward search over ONE haystack that reuses earlier answers. Every
/// call must pass the same haystack; positions are absolute byte offsets.
///
/// It keeps no table, only three facts learned from real scans: the
/// earliest start known to have no occurrence after it, and two
/// `from..=p` spans known to hold no occurrence before `p` (the most
/// recent and the widest, so short probes in between do not evict a long
/// one).
pub(crate) struct ForwardFind<'n> {
    needle: Needle<'n>,
    none_from: usize,
    recent: Option<(usize, usize)>,
    widest: Option<(usize, usize)>,
}

enum Needle<'n> {
    Str(&'n str),
    AnyByte(&'n [u8]),
}

impl<'n> ForwardFind<'n> {
    /// Search for the substring `needle`.
    pub(crate) fn new(needle: &'n str) -> Self {
        Self::with(Needle::Str(needle))
    }

    /// Search for any one of the ASCII bytes in `set`.
    pub(crate) fn any_byte(set: &'n [u8]) -> Self {
        Self::with(Needle::AnyByte(set))
    }

    fn with(needle: Needle<'n>) -> Self {
        Self {
            needle,
            none_from: usize::MAX,
            recent: None,
            widest: None,
        }
    }

    /// Absolute start of the first occurrence at or after `from`.
    pub(crate) fn find(&mut self, hay: &str, from: usize) -> Option<usize> {
        if from >= self.none_from {
            return None;
        }
        for (start, p) in [self.recent, self.widest].into_iter().flatten() {
            if (start..=p).contains(&from) {
                return Some(p);
            }
        }
        let rest = hay.get(from..)?;
        let found = match self.needle {
            Needle::Str(n) => rest.find(n),
            Needle::AnyByte(set) => rest.bytes().position(|b| set.contains(&b)),
        };
        match found {
            None => {
                self.none_from = self.none_from.min(from);
                None
            }
            Some(off) => {
                let span = (from, from + off);
                self.recent = Some(span);
                if self.widest.is_none_or(|(a, b)| b - a < off) {
                    self.widest = Some(span);
                }
                Some(from + off)
            }
        }
    }
}

/// The same reuse for a search the caller supplies, bounded by `to`: the
/// search must return the first match at or after its argument and before
/// `to`. A different `to` (another line) starts afresh.
pub(crate) struct SearchMemo {
    to: usize,
    none_from: usize,
    span: Option<(usize, usize)>,
}

impl SearchMemo {
    pub(crate) fn new() -> Self {
        Self {
            to: usize::MAX,
            none_from: usize::MAX,
            span: None,
        }
    }

    pub(crate) fn find(
        &mut self,
        from: usize,
        to: usize,
        search: impl FnOnce(usize) -> Option<usize>,
    ) -> Option<usize> {
        if to != self.to {
            *self = Self::new();
            self.to = to;
        }
        if from >= self.none_from {
            return None;
        }
        if let Some((start, p)) = self.span {
            if (start..=p).contains(&from) {
                return Some(p);
            }
        }
        let found = search(from);
        match found {
            None => self.none_from = self.none_from.min(from),
            Some(p) => self.span = Some((from, p)),
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::ForwardFind;

    #[test]
    fn matches_plain_find_for_every_start() {
        let hays = ["", "]]", "a]]b]]c", "]]]]", "x]] ]]]", "é]]ü]]"];
        for hay in hays {
            for needle in ["]]", "]"] {
                // Forward order, as the scanners use it.
                let mut f = ForwardFind::new(needle);
                for from in 0..=hay.len() {
                    if !hay.is_char_boundary(from) {
                        continue;
                    }
                    let want = hay[from..].find(needle).map(|p| from + p);
                    assert_eq!(f.find(hay, from), want, "{hay:?} {needle:?} {from}");
                }
                // Backward order must not reuse a stale answer.
                let mut f = ForwardFind::new(needle);
                for from in (0..=hay.len()).rev() {
                    if !hay.is_char_boundary(from) {
                        continue;
                    }
                    let want = hay[from..].find(needle).map(|p| from + p);
                    assert_eq!(f.find(hay, from), want, "rev {hay:?} {needle:?} {from}");
                }
            }
        }
    }

    #[test]
    fn interleaved_short_probes_keep_long_answers() {
        // Pattern of the asset label scan: a short probe, then a long one
        // from a later start, per attempt.
        let n = 100_000;
        let hay = format!("{}](", "[".repeat(n)) + &"x".repeat(n);
        let mut stop = ForwardFind::any_byte(b"[]");
        let started = std::time::Instant::now();
        for k in 0..n {
            assert_eq!(
                stop.find(&hay, k + 1),
                Some(if k + 1 < n { k + 1 } else { n })
            );
            assert_eq!(stop.find(&hay, n + 1), None);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        let mut far = ForwardFind::new(")");
        let hay = "(".repeat(n) + ")";
        for k in 0..n {
            assert_eq!(far.find(&hay, k), Some(n));
            assert_eq!(far.find(&hay, k), Some(n));
        }
    }

    #[test]
    fn any_byte_matches_plain_search() {
        let hay = "ab[c]d(é)";
        for from in 0..=hay.len() {
            if !hay.is_char_boundary(from) {
                continue;
            }
            let want = hay[from..].find(['[', ']']).map(|p| from + p);
            assert_eq!(ForwardFind::any_byte(b"[]").find(hay, from), want);
        }
    }

    #[test]
    fn search_memo_matches_direct_search_and_resets_per_bound() {
        let hay = "a.b..c...b";
        let first_b = |from: usize, to: usize| hay[from..to].find('b').map(|p| from + p);
        let mut memo = super::SearchMemo::new();
        for to in [hay.len(), 5, hay.len()] {
            for from in 0..=to {
                assert_eq!(
                    memo.find(from, to, |f| first_b(f, to)),
                    first_b(from, to),
                    "{from} {to}"
                );
            }
        }
    }

    #[test]
    fn many_unclosed_openers_scan_linearly() {
        let hay = "[[".repeat(200_000);
        let mut f = ForwardFind::new("]]");
        let started = std::time::Instant::now();
        for from in (0..hay.len()).step_by(2) {
            assert_eq!(f.find(&hay, from), None);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }
}
