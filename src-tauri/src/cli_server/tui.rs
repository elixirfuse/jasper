//! Pure state machine for the CLI daemon's interactive TUI mode (EH-0009).
//!
//! Nothing in this module touches a socket, a real TTY, or `stdin`/`stdout`
//! directly — it decodes already-read bytes into [`Key`]s, applies them to a
//! [`LineBuffer`], and renders ANSI escape sequences as plain `String`s for
//! the caller to write. Keeping I/O out lets the line-editing logic (Ctrl+A/
//! E/U/K/W, Alt+B/F, Backspace/Delete) be covered by ordinary unit tests
//! without a raw-mode terminal.
//!
//! The daemon (bite 2 of this card) is the I/O shell: it puts the client's
//! terminal into raw mode, reads bytes off the socket, feeds them through
//! [`decode_keys`] and [`TuiSession::apply`], and writes the returned render
//! string back.

/// A decoded terminal input event. Multi-byte sequences (Alt+letter is
/// ESC followed by the letter; arrow keys are `ESC [ A/B/C/D`) are folded
/// into a single `Key` by [`decode_keys`] so callers never see raw escape
/// bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A printable character to insert at the cursor.
    Char(char),
    /// Ctrl+A: move cursor to start of line.
    CtrlA,
    /// Ctrl+E: move cursor to end of line.
    CtrlE,
    /// Ctrl+U: delete from start of line to cursor.
    CtrlU,
    /// Ctrl+K: delete from cursor to end of line.
    CtrlK,
    /// Ctrl+W: delete the word before the cursor.
    CtrlW,
    /// Ctrl+C: interrupt the current line (caller decides: clear or exit).
    CtrlC,
    /// Ctrl+D: EOF signal (exit) when the line is empty; otherwise ignored.
    CtrlD,
    /// Ctrl+R: enter (or step to the next older match within) reverse
    /// history search (EH-0011 §4).
    CtrlR,
    /// Alt+B: move cursor back one word.
    AltB,
    /// Alt+F: move cursor forward one word.
    AltF,
    /// Backspace: delete the character before the cursor.
    Backspace,
    /// Delete (forward delete): delete the character at the cursor.
    Delete,
    /// Left arrow: move cursor one character left.
    Left,
    /// Right arrow: move cursor one character right.
    Right,
    /// Enter/Return: submit the current line.
    Enter,
    /// Tab: cycle forward through completion candidates (EH-0010).
    Tab,
    /// Shift+Tab (`ESC [ Z`, the standard "back-tab" CSI sequence): cycle
    /// backward through completion candidates (EH-0010).
    BackTab,
    /// Anything not decoded above (unsupported escape sequence, stray
    /// control byte, etc). Callers should ignore it.
    Unknown,
}

/// Decode a chunk of raw terminal bytes into zero or more [`Key`]s.
///
/// This is a best-effort decoder over whatever bytes happen to be available
/// in one read — it does not buffer partial escape sequences across calls.
/// A `read()` from a real TTY essentially never splits a short escape
/// sequence like `ESC [ A` across two reads (they're written by the
/// terminal in a single write syscall), so this simplification is fine for
/// an interactive line editor; a lone trailing `ESC` with no follow-up bytes
/// in the same chunk decodes to `Key::Unknown` rather than blocking for more
/// input.
pub fn decode_keys(bytes: &[u8]) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            0x1b => {
                // Escape sequence: `ESC [ <letter>` (CSI, e.g. arrow keys) or
                // `ESC <letter>` (Alt+letter, sent by most terminals as
                // "meta sends escape").
                if i + 2 < bytes.len() && bytes[i + 1] == b'[' {
                    let key = match bytes[i + 2] {
                        b'D' => Key::Left,
                        b'C' => Key::Right,
                        b'Z' => Key::BackTab,
                        _ => Key::Unknown,
                    };
                    keys.push(key);
                    i += 3;
                } else if i + 1 < bytes.len() {
                    let key = match bytes[i + 1] {
                        b'b' | b'B' => Key::AltB,
                        b'f' | b'F' => Key::AltF,
                        _ => Key::Unknown,
                    };
                    keys.push(key);
                    i += 2;
                } else {
                    keys.push(Key::Unknown);
                    i += 1;
                }
            }
            0x01 => {
                keys.push(Key::CtrlA);
                i += 1;
            }
            0x05 => {
                keys.push(Key::CtrlE);
                i += 1;
            }
            0x15 => {
                keys.push(Key::CtrlU);
                i += 1;
            }
            0x0b => {
                keys.push(Key::CtrlK);
                i += 1;
            }
            0x17 => {
                keys.push(Key::CtrlW);
                i += 1;
            }
            0x03 => {
                keys.push(Key::CtrlC);
                i += 1;
            }
            0x04 => {
                keys.push(Key::CtrlD);
                i += 1;
            }
            0x12 => {
                keys.push(Key::CtrlR);
                i += 1;
            }
            0x7f | 0x08 => {
                // DEL (0x7f) is what most terminals send for Backspace;
                // 0x08 (BS) shows up on some legacy/Windows clients.
                keys.push(Key::Backspace);
                i += 1;
            }
            b'\r' | b'\n' => {
                keys.push(Key::Enter);
                i += 1;
            }
            0x09 => {
                keys.push(Key::Tab);
                i += 1;
            }
            _ => {
                // Decode one UTF-8 scalar value starting at `i` so
                // multi-byte characters (accents, CJK, emoji) round-trip
                // instead of being split into mojibake `Key::Char`s.
                let rest = &bytes[i..];
                match std::str::from_utf8(rest) {
                    Ok(s) => {
                        if let Some(c) = s.chars().next() {
                            keys.push(Key::Char(c));
                            i += c.len_utf8();
                        } else {
                            i += 1;
                        }
                    }
                    Err(e) => {
                        // Valid UTF-8 prefix (if any) before the error, plus
                        // one raw byte for the invalid part so we still make
                        // forward progress instead of looping forever.
                        let valid_up_to = e.valid_up_to();
                        if valid_up_to > 0 {
                            // Safe: `valid_up_to` is exactly the length of a
                            // valid UTF-8 prefix, guaranteed by `Utf8Error`.
                            if let Some(c) = std::str::from_utf8(&rest[..valid_up_to])
                                .unwrap()
                                .chars()
                                .next()
                            {
                                keys.push(Key::Char(c));
                                i += c.len_utf8();
                                continue;
                            }
                        }
                        keys.push(Key::Unknown);
                        i += 1;
                    }
                }
            }
        }
    }
    keys
}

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

    /// Insert `c` at the cursor and advance the cursor past it.
    pub fn insert(&mut self, c: char) {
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
    /// immediately before the cursor begins, using whitespace as the
    /// separator. Unlike [`Self::word_back_boundary`] this does NOT skip
    /// trailing whitespace first — completing right after a space should
    /// offer candidates for a fresh (empty) token, not reach back into the
    /// previous word.
    pub fn word_start_before_cursor(&self) -> usize {
        let mut i = self.cursor;
        while i > 0 && !self.chars[i - 1].is_whitespace() {
            i -= 1;
        }
        i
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

/// Outcome of applying one [`Key`] to a [`TuiSession`], telling the I/O
/// shell (bite 2) what to do next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    /// The buffer changed (or the cursor moved); re-render the prompt line.
    Redraw,
    /// Enter was pressed: the caller should dispatch `line` as a command
    /// and then start a fresh buffer.
    Submit(String),
    /// Ctrl+D on an empty line, or another signal to end the session.
    Exit,
    /// Ctrl+C: caller decides whether to abort the current line (readline
    /// behavior) or exit the session; the buffer is already cleared.
    Interrupt,
    /// The key had no effect (e.g. Left at column 0); nothing to redraw.
    Ignored,
}

/// Active Tab-completion cycle state (EH-0010): the token span in the
/// buffer being completed, the candidate list compiled for it, and which
/// candidate is currently inserted. Kept separate from [`LineBuffer`] so
/// the buffer itself stays a plain line editor with no completion concept.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CompletionState {
    /// Char index where the completed token starts.
    start: usize,
    /// Char index just past the currently-inserted candidate text. Used to
    /// detect whether the buffer still matches what the last cycle step
    /// inserted (if not, the user edited the line and a fresh lookup is due).
    end: usize,
    candidates: Vec<String>,
    index: usize,
}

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
fn history_search_before(history: &[String], query: &str, before: usize) -> Option<HistoryMatch> {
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
struct SearchState {
    query: String,
    /// History indices strictly before this are eligible for the next
    /// match. Reset to the full history length whenever the query changes
    /// (a fresh search should always prefer the most recent match again);
    /// pulled back to the last match's index by a repeated Ctrl+R so that
    /// press steps to the next *older* match instead of re-finding the
    /// same one.
    upper_bound: usize,
}

/// The interactive line-editing session: a [`LineBuffer`] plus the policy
/// for turning decoded [`Key`]s into buffer edits and [`SessionEvent`]s.
#[derive(Debug, Clone, Default)]
pub struct TuiSession {
    buffer: LineBuffer,
    completion: Option<CompletionState>,
    /// Submitted lines, oldest first (EH-0011). Consecutive duplicate
    /// submissions are collapsed into one entry, matching common shell
    /// history conventions.
    history: Vec<String>,
    /// `Some` while in reverse-history-search mode (Ctrl+R, EH-0011 §4).
    search: Option<SearchState>,
}

impl TuiSession {
    /// A new session with an empty line buffer.
    pub fn new() -> Self {
        Self::default()
    }

    /// The current line buffer (read-only access for rendering).
    pub fn buffer(&self) -> &LineBuffer {
        &self.buffer
    }

    /// The session's submitted-command history, oldest first (read-only,
    /// for rendering/testing).
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// Reverse-search this session's own history for `query` (see
    /// [`history_search`]).
    pub fn search_history(&self, query: &str) -> Option<HistoryMatch> {
        history_search(&self.history, query)
    }

    /// Whether the session is currently in reverse-history-search mode.
    pub fn is_searching(&self) -> bool {
        self.search.is_some()
    }

    /// The current search query and its best match (if any), for the
    /// caller to render. `None` when not in search mode.
    pub fn search_state(&self) -> Option<(&str, Option<HistoryMatch>)> {
        self.search.as_ref().map(|s| {
            let m = history_search_before(&self.history, &s.query, s.upper_bound);
            (s.query.as_str(), m)
        })
    }

    /// Record `line` in history unless it repeats the immediately
    /// preceding entry. Empty lines (bare Enter) are never recorded.
    fn push_history(&mut self, line: &str) {
        if line.is_empty() {
            return;
        }
        if self.history.last().map(String::as_str) != Some(line) {
            self.history.push(line.to_string());
        }
    }

    /// Handle Tab (`forward = true`) / Shift+Tab (`forward = false`):
    /// cycle through completion candidates compiled from `sources` (see
    /// [`crate::cli_server::completions::compile`]) for the token
    /// immediately before the cursor.
    ///
    /// Repeated presses without any other edit in between cycle through the
    /// same candidate list (wrapping); any other key application clears the
    /// cycle (via [`Self::apply`]) so the next Tab starts a fresh lookup
    /// against whatever the user has typed since.
    pub fn cycle_completion(
        &mut self,
        sources: &crate::cli_server::completions::CandidateSources,
        forward: bool,
    ) -> SessionEvent {
        let continuing = self
            .completion
            .as_ref()
            .is_some_and(|c| c.end == self.buffer.cursor());

        if !continuing {
            let start = self.buffer.word_start_before_cursor();
            let prefix = self.buffer.slice(start, self.buffer.cursor());
            let candidates = crate::cli_server::completions::compile(sources, &prefix);
            if candidates.is_empty() {
                self.completion = None;
                return SessionEvent::Ignored;
            }
            // First press starts on the first (forward) or last (backward)
            // candidate so a single Shift+Tab feels like "the previous one".
            let index = if forward { 0 } else { candidates.len() - 1 };
            self.completion = Some(CompletionState {
                start,
                end: self.buffer.cursor(),
                candidates,
                index,
            });
        } else if let Some(state) = self.completion.as_mut() {
            let len = state.candidates.len();
            state.index = if forward {
                (state.index + 1) % len
            } else {
                (state.index + len - 1) % len
            };
        }

        // Safe: the branch above always leaves `self.completion` populated.
        let state = self
            .completion
            .as_ref()
            .expect("completion state set above");
        let candidate = state.candidates[state.index].clone();
        self.buffer
            .replace_range(state.start, state.end, &candidate);
        if let Some(state) = self.completion.as_mut() {
            state.end = self.buffer.cursor();
        }
        SessionEvent::Redraw
    }

    /// Apply one decoded key to the session, mutating the buffer as needed
    /// and returning what the caller should do next. Tab/Shift+Tab are
    /// handled separately by [`Self::cycle_completion`] (they need the
    /// candidate sources the daemon collects); any other key here clears an
    /// in-progress completion cycle so the next Tab starts fresh.
    pub fn apply(&mut self, key: Key) -> SessionEvent {
        if self.search.is_some() {
            return self.apply_search_key(key);
        }
        if !matches!(key, Key::Tab | Key::BackTab) {
            self.completion = None;
        }
        match key {
            Key::CtrlR => {
                self.search = Some(SearchState {
                    query: String::new(),
                    upper_bound: self.history.len(),
                });
                SessionEvent::Redraw
            }
            Key::Char(c) => {
                self.buffer.insert(c);
                SessionEvent::Redraw
            }
            Key::CtrlA => {
                if self.buffer.cursor() == 0 {
                    SessionEvent::Ignored
                } else {
                    self.buffer.move_home();
                    SessionEvent::Redraw
                }
            }
            Key::CtrlE => {
                if self.buffer.cursor() == self.buffer.len() {
                    SessionEvent::Ignored
                } else {
                    self.buffer.move_end();
                    SessionEvent::Redraw
                }
            }
            Key::CtrlU => {
                if self.buffer.cursor() == 0 {
                    SessionEvent::Ignored
                } else {
                    self.buffer.clear_to_start();
                    SessionEvent::Redraw
                }
            }
            Key::CtrlK => {
                if self.buffer.cursor() == self.buffer.len() {
                    SessionEvent::Ignored
                } else {
                    self.buffer.clear_to_end();
                    SessionEvent::Redraw
                }
            }
            Key::CtrlW => {
                if self.buffer.cursor() == 0 {
                    SessionEvent::Ignored
                } else {
                    self.buffer.delete_word_before();
                    SessionEvent::Redraw
                }
            }
            Key::AltB => {
                let before = self.buffer.cursor();
                self.buffer.move_word_back();
                if self.buffer.cursor() == before {
                    SessionEvent::Ignored
                } else {
                    SessionEvent::Redraw
                }
            }
            Key::AltF => {
                let before = self.buffer.cursor();
                self.buffer.move_word_forward();
                if self.buffer.cursor() == before {
                    SessionEvent::Ignored
                } else {
                    SessionEvent::Redraw
                }
            }
            Key::Backspace => {
                if self.buffer.cursor() == 0 {
                    SessionEvent::Ignored
                } else {
                    self.buffer.backspace();
                    SessionEvent::Redraw
                }
            }
            Key::Delete => {
                if self.buffer.cursor() == self.buffer.len() {
                    SessionEvent::Ignored
                } else {
                    self.buffer.delete();
                    SessionEvent::Redraw
                }
            }
            Key::Left => {
                if self.buffer.cursor() == 0 {
                    SessionEvent::Ignored
                } else {
                    self.buffer.move_left();
                    SessionEvent::Redraw
                }
            }
            Key::Right => {
                if self.buffer.cursor() == self.buffer.len() {
                    SessionEvent::Ignored
                } else {
                    self.buffer.move_right();
                    SessionEvent::Redraw
                }
            }
            Key::Enter => {
                let line = self.buffer.as_str();
                self.buffer = LineBuffer::new();
                self.push_history(&line);
                SessionEvent::Submit(line)
            }
            Key::CtrlC => {
                self.buffer = LineBuffer::new();
                SessionEvent::Interrupt
            }
            Key::CtrlD => {
                if self.buffer.is_empty() {
                    SessionEvent::Exit
                } else {
                    SessionEvent::Ignored
                }
            }
            // Tab/BackTab need candidate sources the caller must fetch, so
            // they're driven through `cycle_completion` instead — a caller
            // that routes them through `apply` (e.g. by accident) just gets
            // a no-op rather than a panic.
            Key::Tab | Key::BackTab => SessionEvent::Ignored,
            Key::Unknown => SessionEvent::Ignored,
        }
    }

    /// Apply one key while reverse-history-search mode is active (EH-0011
    /// §4). Typing refines the query, Ctrl+R again steps to the next older
    /// match, Enter submits the matched line, Ctrl+C cancels back to an
    /// empty line, and any other key exits search mode with the current
    /// match (if any) copied into the buffer for further editing.
    fn apply_search_key(&mut self, key: Key) -> SessionEvent {
        // Safe: only called when `self.search.is_some()`.
        let state = self.search.as_mut().expect("search mode active");
        match key {
            Key::CtrlR => {
                if let Some(m) =
                    history_search_before(&self.history, &state.query, state.upper_bound)
                {
                    state.upper_bound = m.index;
                }
                SessionEvent::Redraw
            }
            Key::Char(c) => {
                state.query.push(c);
                state.upper_bound = self.history.len();
                SessionEvent::Redraw
            }
            Key::Backspace => {
                if state.query.pop().is_some() {
                    state.upper_bound = self.history.len();
                    SessionEvent::Redraw
                } else {
                    SessionEvent::Ignored
                }
            }
            Key::Enter => {
                let query = std::mem::take(&mut state.query);
                let upper_bound = state.upper_bound;
                self.search = None;
                match history_search_before(&self.history, &query, upper_bound) {
                    Some(m) => {
                        self.buffer = LineBuffer::new();
                        self.push_history(&m.line);
                        SessionEvent::Submit(m.line)
                    }
                    None => SessionEvent::Redraw,
                }
            }
            Key::CtrlC => {
                self.search = None;
                SessionEvent::Redraw
            }
            _ => {
                // Any other key exits search mode, accepting the current
                // match (if any) into the line buffer so ordinary editing
                // can continue from there — mirrors readline's behavior of
                // "land the found line, then let you keep typing".
                let query = std::mem::take(&mut state.query);
                let upper_bound = state.upper_bound;
                let matched =
                    history_search_before(&self.history, &query, upper_bound).map(|m| m.line);
                self.search = None;
                if let Some(line) = matched {
                    self.buffer = LineBuffer::new();
                    for c in line.chars() {
                        self.buffer.insert(c);
                    }
                }
                SessionEvent::Redraw
            }
        }
    }
}

/// Pure ANSI escape-sequence builders. No terminal-capability detection
/// (e.g. terminfo) — these target the common VT100/xterm subset every
/// terminal Jasper is likely to run in supports, matching the rest of the
/// codebase's "keep it simple, no extra dependency" stance.
pub mod ansi {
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
}

#[cfg(test)]
mod tests {
    //! Line-edit operations (EH-0009 bite 3): Ctrl+A/E/U/K/W, Alt+B/F over
    //! the pure `LineBuffer`/`TuiSession` state machine — no socket, no tty.

    use super::*;

    fn buf_with(text: &str, cursor: usize) -> LineBuffer {
        let mut b = LineBuffer::new();
        for c in text.chars() {
            b.insert(c);
        }
        // insert() leaves the cursor at the end; move it back to the
        // requested position via repeated move_left so tests can express
        // "cursor in the middle of the word" setups without a public seek
        // method.
        while b.cursor() > cursor {
            b.move_left();
        }
        b
    }

    #[test]
    fn ctrl_a_moves_cursor_to_start() {
        let mut b = buf_with("hello world", 11);
        b.move_home();
        assert_eq!(b.cursor(), 0);
        assert_eq!(b.as_str(), "hello world");
    }

    #[test]
    fn ctrl_e_moves_cursor_to_end() {
        let mut b = buf_with("hello world", 0);
        b.move_end();
        assert_eq!(b.cursor(), 11);
    }

    #[test]
    fn ctrl_u_clears_to_start() {
        let mut b = buf_with("hello world", 6); // cursor just after "hello "
        b.clear_to_start();
        assert_eq!(b.as_str(), "world");
        assert_eq!(b.cursor(), 0);
    }

    #[test]
    fn ctrl_k_clears_to_end() {
        let mut b = buf_with("hello world", 5); // cursor right after "hello"
        b.clear_to_end();
        assert_eq!(b.as_str(), "hello");
        assert_eq!(b.cursor(), 5);
    }

    #[test]
    fn ctrl_w_deletes_word_before_cursor() {
        let mut b = buf_with("hello world", 11);
        b.delete_word_before();
        assert_eq!(b.as_str(), "hello ");
        assert_eq!(b.cursor(), 6);
    }

    #[test]
    fn ctrl_w_skips_trailing_whitespace_before_deleting() {
        // Cursor sits after trailing spaces: readline semantics skip the
        // whitespace first, then delete the word behind it.
        let mut b = buf_with("hello   ", 8);
        b.delete_word_before();
        assert_eq!(b.as_str(), "");
        assert_eq!(b.cursor(), 0);
    }

    #[test]
    fn alt_b_moves_back_one_word_without_deleting() {
        let mut b = buf_with("hello world", 11);
        b.move_word_back();
        assert_eq!(b.cursor(), 6);
        assert_eq!(b.as_str(), "hello world");
    }

    #[test]
    fn alt_f_moves_forward_one_word() {
        let mut b = buf_with("hello world", 0);
        b.move_word_forward();
        assert_eq!(b.cursor(), 5);
        assert_eq!(b.as_str(), "hello world");
    }

    #[test]
    fn alt_f_skips_leading_whitespace_then_the_word() {
        let mut b = buf_with("hello  world", 5); // cursor right after "hello"
        b.move_word_forward();
        assert_eq!(b.cursor(), 12);
    }

    #[test]
    fn decode_keys_maps_ctrl_bytes() {
        let keys = decode_keys(&[0x01, 0x05, 0x15, 0x0b, 0x17]);
        assert_eq!(
            keys,
            vec![Key::CtrlA, Key::CtrlE, Key::CtrlU, Key::CtrlK, Key::CtrlW]
        );
    }

    #[test]
    fn decode_keys_maps_alt_b_and_alt_f_escape_sequences() {
        // Meta-sends-escape: ESC followed by the bare letter.
        let keys = decode_keys(b"\x1bb\x1bf");
        assert_eq!(keys, vec![Key::AltB, Key::AltF]);
    }

    #[test]
    fn session_apply_ctrl_a_e_u_k_w_produce_expected_buffer_and_cursor() {
        let mut session = TuiSession::new();
        for c in "hello world".chars() {
            session.apply(Key::Char(c));
        }
        assert_eq!(session.buffer().as_str(), "hello world");
        assert_eq!(session.buffer().cursor(), 11);

        assert_eq!(session.apply(Key::CtrlA), SessionEvent::Redraw);
        assert_eq!(session.buffer().cursor(), 0);

        assert_eq!(session.apply(Key::CtrlE), SessionEvent::Redraw);
        assert_eq!(session.buffer().cursor(), 11);

        assert_eq!(session.apply(Key::AltB), SessionEvent::Redraw);
        assert_eq!(session.buffer().cursor(), 6);

        assert_eq!(session.apply(Key::CtrlK), SessionEvent::Redraw);
        assert_eq!(session.buffer().as_str(), "hello ");
        assert_eq!(session.buffer().cursor(), 6);

        assert_eq!(session.apply(Key::CtrlU), SessionEvent::Redraw);
        assert_eq!(session.buffer().as_str(), "");
        assert_eq!(session.buffer().cursor(), 0);

        // With an empty buffer, Ctrl+A/E/U/K and Alt+B/F are no-ops.
        assert_eq!(session.apply(Key::CtrlA), SessionEvent::Ignored);
        assert_eq!(session.apply(Key::CtrlE), SessionEvent::Ignored);
        assert_eq!(session.apply(Key::CtrlU), SessionEvent::Ignored);
        assert_eq!(session.apply(Key::CtrlK), SessionEvent::Ignored);
        assert_eq!(session.apply(Key::CtrlW), SessionEvent::Ignored);
        assert_eq!(session.apply(Key::AltB), SessionEvent::Ignored);
        assert_eq!(session.apply(Key::AltF), SessionEvent::Ignored);
    }

    #[test]
    fn session_apply_alt_f_moves_forward_after_alt_b() {
        let mut session = TuiSession::new();
        for c in "foo bar".chars() {
            session.apply(Key::Char(c));
        }
        session.apply(Key::CtrlA); // cursor -> 0
        assert_eq!(session.apply(Key::AltF), SessionEvent::Redraw);
        assert_eq!(session.buffer().cursor(), 3); // end of "foo"
    }

    // ── Tab/Shift+Tab completion cycling (EH-0010 bite 2) ──────────────

    use crate::cli_server::completions::CandidateSources;

    fn sources(commands: &[&str]) -> CandidateSources {
        CandidateSources {
            commands: commands.iter().map(|s| s.to_string()).collect(),
            files: Vec::new(),
            vaults: Vec::new(),
        }
    }

    #[test]
    fn decode_keys_maps_tab_and_shift_tab() {
        // Tab is a bare 0x09 byte; Shift+Tab is the standard CSI back-tab
        // sequence `ESC [ Z`.
        let keys = decode_keys(&[0x09]);
        assert_eq!(keys, vec![Key::Tab]);
        let keys = decode_keys(b"\x1b[Z");
        assert_eq!(keys, vec![Key::BackTab]);
    }

    #[test]
    fn tab_cycles_forward_through_matching_candidates_and_wraps() {
        let src = sources(&["toggle-bold", "toggle-italic", "close-tab"]);
        let mut session = TuiSession::new();
        for c in "toggle-".chars() {
            session.apply(Key::Char(c));
        }

        assert_eq!(session.cycle_completion(&src, true), SessionEvent::Redraw);
        assert_eq!(session.buffer().as_str(), "toggle-bold");

        assert_eq!(session.cycle_completion(&src, true), SessionEvent::Redraw);
        assert_eq!(session.buffer().as_str(), "toggle-italic");

        // Wraps back to the first candidate on a third Tab.
        assert_eq!(session.cycle_completion(&src, true), SessionEvent::Redraw);
        assert_eq!(session.buffer().as_str(), "toggle-bold");
    }

    #[test]
    fn shift_tab_starts_from_the_last_candidate_and_cycles_backward() {
        let src = sources(&["toggle-bold", "toggle-italic"]);
        let mut session = TuiSession::new();
        for c in "toggle-".chars() {
            session.apply(Key::Char(c));
        }

        // First Shift+Tab lands on the last candidate ("the previous one").
        assert_eq!(session.cycle_completion(&src, false), SessionEvent::Redraw);
        assert_eq!(session.buffer().as_str(), "toggle-italic");

        assert_eq!(session.cycle_completion(&src, false), SessionEvent::Redraw);
        assert_eq!(session.buffer().as_str(), "toggle-bold");
    }

    #[test]
    fn tab_with_no_match_is_ignored_and_leaves_buffer_unchanged() {
        let src = sources(&["toggle-bold"]);
        let mut session = TuiSession::new();
        for c in "zzz".chars() {
            session.apply(Key::Char(c));
        }
        assert_eq!(session.cycle_completion(&src, true), SessionEvent::Ignored);
        assert_eq!(session.buffer().as_str(), "zzz");
    }

    #[test]
    fn typing_after_a_completion_starts_a_fresh_lookup_on_the_next_tab() {
        let src = sources(&["toggle-bold", "toggle-italic"]);
        let mut session = TuiSession::new();
        for c in "toggle-".chars() {
            session.apply(Key::Char(c));
        }
        session.cycle_completion(&src, true); // -> "toggle-bold"
        assert_eq!(session.buffer().as_str(), "toggle-bold");

        // Typing anything (even a no-op-adjacent key) clears the cycle via
        // `apply`, so the next Tab re-derives the prefix from the current
        // buffer instead of continuing the old candidate list.
        session.apply(Key::Char('z'));
        assert_eq!(session.buffer().as_str(), "toggle-boldz");
        // "toggle-boldz" matches nothing, so this Tab is a no-op.
        assert_eq!(session.cycle_completion(&src, true), SessionEvent::Ignored);
        assert_eq!(session.buffer().as_str(), "toggle-boldz");
    }

    #[test]
    fn apply_ignores_tab_and_backtab_directly() {
        // Routing Tab/BackTab through `apply` (rather than
        // `cycle_completion`) has no candidate sources to work with, so it
        // must be a safe no-op, not a panic.
        let mut session = TuiSession::new();
        assert_eq!(session.apply(Key::Tab), SessionEvent::Ignored);
        assert_eq!(session.apply(Key::BackTab), SessionEvent::Ignored);
    }

    // ── Reverse history search matcher (EH-0011 bite 3) ─────────────────

    fn hist(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn history_search_returns_most_recent_match_first() {
        let history = hist(&["git status", "cargo build", "git log"]);
        let m = history_search(&history, "git").expect("expected a match");
        // "git log" (index 2) is more recent than "git status" (index 0).
        assert_eq!(m.index, 2);
        assert_eq!(m.line, "git log");
        assert_eq!(m.start, 0);
        assert_eq!(m.end, 3);
    }

    #[test]
    fn history_search_finds_substring_mid_line_with_correct_offsets() {
        let history = hist(&["cargo test --lib"]);
        let m = history_search(&history, "test").expect("expected a match");
        assert_eq!(m.index, 0);
        assert_eq!(m.start, 6);
        assert_eq!(m.end, 10);
    }

    #[test]
    fn history_search_empty_query_matches_nothing() {
        let history = hist(&["anything", "at all"]);
        assert_eq!(history_search(&history, ""), None);
    }

    #[test]
    fn history_search_no_match_returns_none() {
        let history = hist(&["git status", "cargo build"]);
        assert_eq!(history_search(&history, "zzz"), None);
    }

    #[test]
    fn history_search_empty_history_returns_none() {
        let history: Vec<String> = Vec::new();
        assert_eq!(history_search(&history, "git"), None);
    }

    #[test]
    fn history_search_offsets_are_char_not_byte_for_multibyte_utf8() {
        // "café " is 5 bytes for "café" (é is 2 bytes) + a space, so a
        // byte-offset match would land one past the correct char offset.
        let history = hist(&["café bar"]);
        let m = history_search(&history, "bar").expect("expected a match");
        // Char offsets: c-a-f-é-space-b-a-r -> "bar" starts at char index 5.
        assert_eq!(m.start, 5);
        assert_eq!(m.end, 8);
        assert_eq!(&m.line[..], "café bar");
    }

    #[test]
    fn history_search_before_steps_to_next_older_match() {
        let history = hist(&["git status", "cargo build", "git log", "git diff"]);
        // Simulate repeated Ctrl+R: first hit is the most recent "git" line.
        let first = history_search_before(&history, "git", history.len()).unwrap();
        assert_eq!(first.index, 3); // "git diff"
        let second = history_search_before(&history, "git", first.index).unwrap();
        assert_eq!(second.index, 2); // "git log"
        let third = history_search_before(&history, "git", second.index).unwrap();
        assert_eq!(third.index, 0); // "git status"
        assert_eq!(history_search_before(&history, "git", third.index), None);
    }

    #[test]
    fn session_search_history_reflects_pushed_history() {
        let mut session = TuiSession::new();
        for line in ["git status", "git log"] {
            for c in line.chars() {
                session.apply(Key::Char(c));
            }
            session.apply(Key::Enter);
        }
        let m = session.search_history("log").expect("expected a match");
        assert_eq!(m.line, "git log");
        assert_eq!(m.index, 1);
    }

    #[test]
    fn ctrl_r_enters_search_mode_and_render_search_line_highlights_match() {
        // End-to-end through the same path the daemon uses: raw byte ->
        // decode_keys -> TuiSession::apply -> render_search_line, so this
        // covers the full Ctrl+R flow headlessly (no raw-mode TTY needed).
        let mut session = TuiSession::new();
        for line in ["git status", "git log"] {
            for c in line.chars() {
                session.apply(Key::Char(c));
            }
            session.apply(Key::Enter);
        }

        let keys = decode_keys(&[0x12]); // Ctrl+R
        assert_eq!(keys, vec![Key::CtrlR]);
        assert_eq!(session.apply(keys[0]), SessionEvent::Redraw);
        assert!(session.is_searching());

        for c in "log".chars() {
            assert_eq!(session.apply(Key::Char(c)), SessionEvent::Redraw);
        }

        let (query, matched) = session.search_state().expect("search mode active");
        assert_eq!(query, "log");
        let matched = matched.expect("expected a match for \"log\"");
        assert_eq!(matched.line, "git log");

        let rendered = ansi::render_search_line(query, Some(&matched));
        assert!(
            rendered.contains("\x1b[33m"),
            "expected yellow SGR highlight in {rendered:?}"
        );
        assert!(rendered.contains("(reverse-i-search)`log':"));
        assert!(rendered.contains("git "));
        assert!(rendered.contains("\x1b[33mlog\x1b[0m"));
    }
}
