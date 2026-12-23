//! Closer searches for the inline parser, kept linear over a whole segment.
//!
//! The parser asks for a closer at every opener. Searching afresh each time is
//! quadratic when openers share one far closer or have none (`*note` on 20,000
//! lines took a minute), so each search remembers its last answer and reuses it
//! while the start stays inside the text it already covers.

use std::collections::HashMap;

/// Bytes the searches of one document may walk: this many times its length,
/// plus a floor for short notes. Real notes stay far below it. It bounds what
/// the memos cannot, such as code spans that pair up differently from every
/// opener; past it the remaining delimiters stay plain text.
pub(super) fn search_budget(doc_len: usize) -> usize {
    doc_len.saturating_mul(32).saturating_add(100_000)
}

/// Finds the next occurrence of one needle for starts that only move forward.
#[derive(Default)]
struct NextStr {
    last: Option<(usize, Option<usize>)>,
}

impl NextStr {
    fn find(&mut self, s: &str, needle: &str, from: usize) -> Option<usize> {
        if let Some((start, hit)) = self.last {
            if from >= start && hit.is_none_or(|h| from <= h) {
                return hit;
            }
        }
        let hit = s[from..].find(needle).map(|rel| from + rel);
        self.last = Some((from, hit));
        hit
    }
}

/// A finished delimiter search: the positions it stood on and what it found.
struct DelimScan {
    start: usize,
    stop: usize,
    /// Stretches it skipped (escapes, code, longer runs) as `(from, to)`.
    jumps: Vec<(usize, usize)>,
    hit: Option<usize>,
}

impl DelimScan {
    /// Did the search stand on `i`? Every step depends only on the position, so
    /// another search that gets there ends with the same answer.
    fn stood_on(&self, i: usize) -> bool {
        if i < self.start || i > self.stop {
            return false;
        }
        let n = self.jumps.partition_point(|j| j.0 < i);
        n == 0 || self.jumps[n - 1].1 <= i
    }
}

pub(super) struct Finder<'a, 'b> {
    /// The text up to the end of the segment being parsed.
    s: &'a str,
    budget: &'b mut usize,
    wiki_close: NextStr,
    bracket_close: NextStr,
    newline: NextStr,
    /// Opening paren of the last link target and where that link ends.
    link: Option<(usize, Option<usize>)>,
    delims: HashMap<(u8, usize), DelimScan>,
}

impl<'a, 'b> Finder<'a, 'b> {
    pub(super) fn new(s: &'a str, budget: &'b mut usize) -> Self {
        Self {
            s,
            budget,
            wiki_close: NextStr::default(),
            bracket_close: NextStr::default(),
            newline: NextStr::default(),
            link: None,
            delims: HashMap::new(),
        }
    }

    /// Charge `n` walked bytes; false once the budget is used up.
    fn spend(&mut self, n: usize) -> bool {
        *self.budget = self.budget.saturating_sub(n);
        *self.budget > 0
    }

    pub(super) fn wiki_close(&mut self, from: usize) -> Option<usize> {
        self.wiki_close.find(self.s, "]]", from)
    }

    pub(super) fn bracket_close(&mut self, from: usize) -> Option<usize> {
        self.bracket_close.find(self.s, "]", from)
    }

    pub(super) fn has_newline(&mut self, from: usize, to: usize) -> bool {
        self.newline
            .find(self.s, "\n", from)
            .is_some_and(|nl| nl < to)
    }

    /// End of the code span whose opening run of `len` backticks ends at `from`.
    pub(super) fn code_end(&mut self, from: usize, len: usize) -> Option<usize> {
        if *self.budget == 0 {
            return None;
        }
        let b = self.s.as_bytes();
        let mut i = from;
        let mut end = None;
        while i < b.len() && b[i] != b'\n' {
            if b[i] == b'`' {
                let run = b[i..].iter().take_while(|&&c| c == b'`').count();
                i += run;
                if run == len {
                    end = Some(i);
                    break;
                }
                continue;
            }
            i += 1;
        }
        self.spend(i - from);
        end
    }

    /// The `)` closing the link target opened at `open`, if the target is one
    /// the preview may show (`accept`).
    pub(super) fn link_close(
        &mut self,
        open: usize,
        accept: impl Fn(&str) -> bool,
    ) -> Option<usize> {
        if let Some((last_open, close)) = self.link {
            if last_open == open {
                return close;
            }
        }
        let close = self
            .paren_close(open)
            .filter(|&c| accept(&self.s[open + 1..c]));
        self.link = Some((open, close));
        close
    }

    fn paren_close(&mut self, open: usize) -> Option<usize> {
        if *self.budget == 0 {
            return None;
        }
        let b = self.s.as_bytes();
        let mut i = open + 1;
        let mut depth = 1usize;
        let mut close = None;
        while i < b.len() && b[i] != b'\n' {
            match b[i] {
                b'\\' if i + 1 < b.len() => i += 1,
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(i);
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        self.spend(i - open);
        close
    }

    /// The run of exactly `run` times `ch` that closes an opener ending at
    /// `from`: same paragraph, outside code, not after a space.
    pub(super) fn delim_close(&mut self, from: usize, ch: u8, run: usize) -> Option<usize> {
        let s = self.s;
        let b = s.as_bytes();
        let mut scan = DelimScan {
            start: from,
            stop: from,
            jumps: Vec::new(),
            hit: None,
        };
        let mut i = from;
        let mut prev_nl = false;
        while i + run <= b.len() {
            if !self.spend(1) {
                return None;
            }
            // Not right after a line break: there the outcome also depends on
            // whether the search counted that break (it ends the paragraph).
            if b[i - 1] != b'\n' {
                if let Some(old) = self.delims.get(&(ch, run)) {
                    if old.stood_on(i) {
                        return old.hit;
                    }
                }
            }
            if b[i] == b'\n' {
                if prev_nl {
                    break;
                }
                prev_nl = true;
                i += 1;
                continue;
            }
            prev_nl = false;
            let mut next = i + 1;
            if b[i] == b'\\' && i + 1 < b.len() {
                next = i + 2;
            } else if b[i] == b'`' {
                let ticks = b[i..].iter().take_while(|&&c| c == b'`').count();
                next = self.code_end(i + ticks, ticks).unwrap_or(i + ticks);
            } else if b[i] == ch {
                let len = b[i..].iter().take_while(|&&c| c == ch).count();
                if len != run {
                    next = i + len;
                } else if !matches!(b[i - 1], b' ' | b'\t' | b'\n') {
                    scan.hit = Some(i);
                    break;
                }
            }
            if next > i + 1 {
                scan.jumps.push((i, next));
            }
            i = next;
        }
        scan.stop = i;
        let hit = scan.hit;
        self.delims.insert((ch, run), scan);
        hit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A remembered answer must be the one a fresh search gives, whatever mix
    /// of escapes, code, runs and line breaks lies between the two starts.
    #[test]
    fn remembered_closers_equal_fresh_searches() {
        const PARTS: [&str; 14] = [
            "*", "**", "***", "_", "==", "~~", "`", "``", "\\", " ", "\n", "a", "é", "x*",
        ];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..4_000 {
            let mut text = String::from("a");
            for _ in 0..40 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                text.push_str(PARTS[(seed % PARTS.len() as u64) as usize]);
            }
            let mut budget = usize::MAX;
            let mut kept = Finder::new(&text, &mut budget);
            for from in 1..text.len() {
                for (ch, run) in [(b'*', 1), (b'*', 2), (b'*', 3), (b'_', 1), (b'=', 2)] {
                    // The parser starts a search right after an opener.
                    if text.as_bytes()[from - 1] != ch {
                        continue;
                    }
                    let mut fresh_budget = usize::MAX;
                    let fresh = Finder::new(&text, &mut fresh_budget).delim_close(from, ch, run);
                    assert_eq!(
                        kept.delim_close(from, ch, run),
                        fresh,
                        "{text:?} from {from} {run}x{}",
                        ch as char
                    );
                }
            }
        }
    }
}
