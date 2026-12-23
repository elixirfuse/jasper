/// Longest line the TUI keeps (chars), far past any real command.
pub const MAX_LINE_CHARS: usize = 4096;

/// A single-line, cursor-addressable text buffer. All positions are in
/// `char`s (not bytes), so cursor arithmetic works correctly with
/// multi-byte UTF-8 input.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineBuffer {
    chars: Vec<char>,
    cursor: usize,
}

impl LineBuffer {
    /// A new, empty buffer with the cursor at position 0.
    pub fn new() -> Self {
        Self::default()
    }

    /// The buffer contents as a `String`.
    pub fn as_str(&self) -> String {
        self.chars.iter().collect()
    }

    /// Current cursor position, in characters from the start of the line.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Number of characters currently in the buffer.
    pub fn len(&self) -> usize {
        self.chars.len()
    }

    /// Whether the buffer has no characters.
    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    /// Insert `c` at the cursor and advance the cursor past it. Ignored once
    /// the line holds [`MAX_LINE_CHARS`]: the keys come from a local socket
    /// client, which must not grow the buffer without bound.
    pub fn insert(&mut self, c: char) {
        if self.chars.len() >= MAX_LINE_CHARS {
            return;
        }
        self.chars.insert(self.cursor, c);
        self.cursor += 1;
    }

    /// Delete the character before the cursor (Backspace). No-op at the
    /// start of the line.
    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.chars.remove(self.cursor);
        }
    }

    /// Delete the character at the cursor (forward Delete). No-op at the
    /// end of the line.
    pub fn delete(&mut self) {
        if self.cursor < self.chars.len() {
            self.chars.remove(self.cursor);
        }
    }

    /// Move the cursor one character left. No-op at the start of the line.
    pub fn move_left(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
        }
    }

    /// Move the cursor one character right. No-op at the end of the line.
    pub fn move_right(&mut self) {
        if self.cursor < self.chars.len() {
            self.cursor += 1;
        }
    }

    /// Ctrl+A: move the cursor to the start of the line.
    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    /// Ctrl+E: move the cursor to the end of the line.
    pub fn move_end(&mut self) {
        self.cursor = self.chars.len();
    }

    /// Ctrl+U: delete from the start of the line up to (not including) the
    /// cursor; the cursor ends at position 0.
    pub fn clear_to_start(&mut self) {
        self.chars.drain(0..self.cursor);
        self.cursor = 0;
    }

    /// Ctrl+K: delete from the cursor to the end of the line.
    pub fn clear_to_end(&mut self) {
        self.chars.truncate(self.cursor);
    }

    /// Ctrl+W: delete the word before the cursor (readline semantics: skip
    /// trailing whitespace immediately before the cursor, then delete back
    /// to the previous whitespace boundary or the start of the line).
    pub fn delete_word_before(&mut self) {
        let start = self.word_back_boundary();
        self.chars.drain(start..self.cursor);
        self.cursor = start;
    }

    /// Alt+B: move the cursor back one word (same boundary rule as
    /// [`Self::delete_word_before`], without deleting).
    pub fn move_word_back(&mut self) {
        self.cursor = self.word_back_boundary();
    }

    /// Alt+F: move the cursor forward one word (skip leading whitespace at
    /// the cursor, then skip to the next whitespace boundary or the end of
    /// the line).
    pub fn move_word_forward(&mut self) {
        let len = self.chars.len();
        let mut i = self.cursor;
        while i < len && self.chars[i].is_whitespace() {
            i += 1;
        }
        while i < len && !self.chars[i].is_whitespace() {
            i += 1;
        }
        self.cursor = i;
    }

    /// Shared boundary logic for Ctrl+W and Alt+B: from the cursor, skip
    /// whitespace backward, then skip non-whitespace backward, returning
    /// the resulting index.
    fn word_back_boundary(&self) -> usize {
        let mut i = self.cursor;
        while i > 0 && self.chars[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !self.chars[i - 1].is_whitespace() {
            i -= 1;
        }
        i
    }

    /// Tab-completion boundary (EH-0010): the index where the token
    /// immediately before the cursor begins, using whitespace outside double
    /// quotes as the separator, like `cli::split_line` does when the line is
    /// run. Unlike [`Self::word_back_boundary`] this does NOT skip
    /// trailing whitespace first — completing right after a space should
    /// offer candidates for a fresh (empty) token, not reach back into the
    /// previous word.
    pub fn word_start_before_cursor(&self) -> usize {
        let (mut start, mut in_quotes) = (0, false);
        for (i, c) in self.chars[..self.cursor].iter().enumerate() {
            if *c == '"' {
                in_quotes = !in_quotes;
            } else if c.is_whitespace() && !in_quotes {
                start = i + 1;
            }
        }
        start
    }

    /// The substring between two char indices (`start..end`).
    pub fn slice(&self, start: usize, end: usize) -> String {
        self.chars[start..end].iter().collect()
    }

    /// Replace the chars in `start..end` with `text`, moving the cursor to
    /// just past the inserted text. Used by Tab-completion to swap the
    /// in-progress token for the next candidate.
    pub fn replace_range(&mut self, start: usize, end: usize, text: &str) {
        let replacement: Vec<char> = text.chars().collect();
        let count = replacement.len();
        self.chars.splice(start..end, replacement);
        self.cursor = start + count;
    }
}
