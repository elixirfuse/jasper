//! What counts as code in a note: fenced blocks and inline backtick spans.
//! One set of rules for the scanner, the comment stripper and live preview.

use std::collections::HashMap;
use std::ops::Range;

/// First run of exactly `len` backticks at or after `from`, on the same line,
/// as `(start, end)`: the closing half of an inline code span.
pub(crate) fn find_closing_backticks(s: &str, from: usize, len: usize) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let mut i = from;
    while i < b.len() && b[i] != b'\n' {
        if b[i] == b'`' {
            let run = run_len(b, i);
            if run == len {
                return Some((i, i + run));
            }
            i += run;
            continue;
        }
        i += 1;
    }
    None
}

/// Length of the run of `b[at]` that starts at `at`.
fn run_len(b: &[u8], at: usize) -> usize {
    b[at..].iter().take_while(|&&c| c == b[at]).count()
}

/// [`find_closing_backticks`] over one line at a time. It first notes where the
/// last run of each length starts, so a run with no closer costs one lookup
/// and a line full of unmatched runs stays linear.
#[derive(Default)]
pub(super) struct CodeSpans {
    line_end: usize,
    last_run: HashMap<usize, usize>,
}

impl CodeSpans {
    /// End of the code span opened by the backtick run at `open`, or `Err` with
    /// the end of that run when nothing closes it (it is plain text then).
    /// `open` must only move forward.
    pub(super) fn close(&mut self, s: &str, open: usize) -> Result<usize, usize> {
        let b = s.as_bytes();
        if open >= self.line_end {
            self.last_run.clear();
            let mut i = open;
            while i < b.len() && b[i] != b'\n' {
                let run = run_len(b, i);
                if b[i] == b'`' {
                    self.last_run.insert(run, i);
                }
                i += run;
            }
            self.line_end = i;
        }
        let len = run_len(b, open);
        let after = open + len;
        if self.last_run.get(&len).is_some_and(|&at| at >= after) {
            if let Some((_, end)) = find_closing_backticks(s, after, len) {
                return Ok(end);
            }
        }
        Err(after)
    }
}

/// The line that opens a fenced code block.
struct FenceOpen {
    ch: u8,
    len: usize,
    /// How many `>` stand before the fence.
    quotes: usize,
    /// Column of the fence itself.
    col: usize,
    /// The fence comes right after a list marker, so `col` is also where the
    /// text of that list item starts.
    in_item: bool,
}

/// A line that can close a fence: its column and run.
struct FenceClose {
    ch: u8,
    len: usize,
    col: usize,
}

/// Skip spaces and tabs from `i`, counting columns (tab stops of 4).
fn skip_blanks(line: &[u8], mut i: usize, mut col: usize) -> (usize, usize) {
    while let Some(b' ' | b'\t') = line.get(i) {
        col += if line[i] == b'\t' { 4 - col % 4 } else { 1 };
        i += 1;
    }
    (i, col)
}

/// Length of a list marker (`-`, `*`, `+`, `1.`, `1)`) that a space follows.
fn list_marker_len(rest: &[u8]) -> Option<usize> {
    let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
    let len = match rest.get(digits)? {
        b'-' | b'*' | b'+' if digits == 0 => 1,
        b'.' | b')' if (1..=9).contains(&digits) => digits + 1,
        _ => return None,
    };
    matches!(rest.get(len), Some(b' ' | b'\t')).then_some(len)
}

fn fence_open(line: &[u8]) -> Option<FenceOpen> {
    let (mut i, mut col) = (0, 0);
    let (mut quotes, mut in_item) = (0, false);
    loop {
        (i, col) = skip_blanks(line, i, col);
        if line.get(i) == Some(&b'>') {
            quotes += 1;
            in_item = false;
            i += 1;
            col += 1;
        } else if let Some(len) = list_marker_len(&line[i..]) {
            in_item = true;
            i += len;
            col += len;
        } else {
            break;
        }
    }
    let ch = *line.get(i).filter(|c| matches!(c, b'`' | b'~'))?;
    let len = run_len(line, i);
    // Backticks later on the line make it inline code, not a fence.
    if len < 3 || (ch == b'`' && line[i + len..].contains(&b'`')) {
        return None;
    }
    Some(FenceOpen {
        ch,
        len,
        quotes,
        col,
        in_item,
    })
}

fn fence_close(line: &[u8], at: usize, col: usize) -> Option<FenceClose> {
    let ch = *line.get(at).filter(|c| matches!(c, b'`' | b'~'))?;
    let len = run_len(line, at);
    (len >= 3 && line[at + len..].trim_ascii().is_empty()).then_some(FenceClose { ch, len, col })
}

impl FenceOpen {
    /// A closer is at least as long as the opener and sits at most three
    /// columns deeper (deeper than that it is text inside the block).
    fn closed_by(&self, c: &FenceClose) -> bool {
        c.ch == self.ch && c.len >= self.len && c.col <= self.col + 3
    }
}

/// Offset and column after the first `quotes` `>` markers of `line`, or `None`
/// when it has fewer.
fn skip_quotes(line: &[u8], quotes: usize) -> Option<(usize, usize)> {
    let (mut i, mut col) = (0, 0);
    for _ in 0..quotes {
        (i, col) = skip_blanks(line, i, col);
        if line.get(i) != Some(&b'>') {
            return None;
        }
        i += 1;
        col += 1;
    }
    Some(skip_blanks(line, i, col))
}

/// Which closers follow a given line, for fences outside quotes. One list per
/// fence character and column (capped), holding only closers that no later one
/// in the same list beats on length, so the first entry after a position is the
/// longest that is left. Asking each opener to search the rest of the text
/// instead is quadratic in a note full of unclosed fences.
struct Closers {
    lists: Vec<Vec<(usize, usize)>>,
}

const CLOSER_COLS: usize = 40;

impl Closers {
    fn new(bytes: &[u8]) -> Self {
        let mut lists = vec![Vec::new(); 2 * CLOSER_COLS];
        let mut start = 0;
        for line in bytes.split_inclusive(|&b| b == b'\n') {
            let (at, col) = skip_blanks(line, 0, 0);
            if let Some(c) = fence_close(line, at, col) {
                let list: &mut Vec<(usize, usize)> = &mut lists[Self::slot(c.ch, c.col)];
                while list.last().is_some_and(|&(_, len)| len <= c.len) {
                    list.pop();
                }
                list.push((start, c.len));
            }
            start += line.len();
        }
        Self { lists }
    }

    fn slot(ch: u8, col: usize) -> usize {
        usize::from(ch == b'~') * CLOSER_COLS + col.min(CLOSER_COLS - 1)
    }

    /// Is there a line after the one starting at `from` that closes `open`?
    fn any_after(&self, from: usize, open: &FenceOpen) -> bool {
        (Self::slot(open.ch, 0)..=Self::slot(open.ch, open.col + 3)).any(|slot| {
            let list = &self.lists[slot];
            let next = list.partition_point(|&(at, _)| at <= from);
            list.get(next).is_some_and(|&(_, len)| len >= open.len)
        })
    }
}

/// Byte ranges of the fenced code blocks in `s`, whole lines, in order.
///
/// A fence may stand behind indentation, `>` markers and list markers. It ends
/// at its closer, or where its quote or list item ends. One that would run to
/// the end of the note is not a fence: a stray "```" must not hide every link
/// below it. With `open_ended` one that starts at column 0 is, as the renderer
/// shows that text as code.
pub(super) fn fenced_blocks(s: &str, open_ended: bool) -> Vec<Range<usize>> {
    let bytes = s.as_bytes();
    if !s.contains("```") && !s.contains("~~~") {
        return Vec::new();
    }
    // Whole line (newline included) that starts at `from`.
    let line_at = |from: usize| {
        let len = bytes[from..].iter().position(|&b| b == b'\n');
        &bytes[from..len.map_or(bytes.len(), |n| from + n + 1)]
    };
    let mut closers: Option<Closers> = None;
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        let line = line_at(start);
        at += line.len();
        let Some(open) = fence_open(line) else {
            continue;
        };
        if open.quotes == 0
            && !open.in_item
            && !(open_ended && open.col == 0)
            && !closers
                .get_or_insert_with(|| Closers::new(bytes))
                .any_after(start, &open)
        {
            continue;
        }
        while at < bytes.len() {
            let line = line_at(at);
            let Some((i, col)) = skip_quotes(line, open.quotes) else {
                break; // the quote ended
            };
            if open.in_item && col < open.col && !line[i..].trim_ascii().is_empty() {
                break; // the list item ended
            }
            at += line.len();
            if fence_close(line, i, col).is_some_and(|c| open.closed_by(&c)) {
                break;
            }
        }
        out.push(start..at);
    }
    out
}

/// Byte ranges of fenced blocks and inline code spans in `s`, in order, for the
/// comment stripper: a fence that is never closed runs to the end.
pub fn code_ranges(s: &str) -> Vec<Range<usize>> {
    let bytes = s.as_bytes();
    let mut fences = fenced_blocks(s, true).into_iter().peekable();
    let mut spans = CodeSpans::default();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(r) = fences.next_if(|r| r.start <= i) {
            i = r.end;
            out.push(r);
        } else if bytes[i] == b'`' {
            match spans.close(s, i) {
                Ok(end) => {
                    out.push(i..end);
                    i = end;
                }
                Err(end) => i = end,
            }
        } else {
            i += 1;
        }
    }
    out
}
