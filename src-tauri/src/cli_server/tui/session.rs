use super::buffer::{LineBuffer, MAX_LINE_CHARS};
use super::history::{history_search, history_search_before, HistoryMatch, SearchState};
use super::key::Key;

/// Most submitted lines kept; the oldest drop first. A long-lived session
/// (or a scripted client) must not grow history without bound.
pub const MAX_HISTORY: usize = 1000;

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
            if self.history.len() >= MAX_HISTORY {
                self.history.remove(0);
            }
            self.history.push(line.to_string());
        }
    }

    /// Handle Tab (`forward = true`) / Shift+Tab (`forward = false`):
    /// cycle through completion candidates compiled from `sources` (see
    /// [`crate::cli_server::completions::compile`]) for the token
    /// immediately before the cursor, or for its value when it is `key=value`.
    /// A candidate with whitespace goes in quoted, or it would run as two
    /// tokens.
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
            let mut start = self.buffer.word_start_before_cursor();
            let mut typed = self.buffer.slice(start, self.buffer.cursor());
            if let Some((key, value)) = typed.split_once('=') {
                start += key.chars().count() + 1;
                typed = value.to_owned();
            }
            let prefix = typed.strip_prefix('"').unwrap_or(&typed);
            let candidates = crate::cli_server::completions::compile(sources, prefix);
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
        let mut candidate = state.candidates[state.index].clone();
        if candidate.contains(char::is_whitespace) {
            candidate = format!("\"{candidate}\"");
        }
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
                if state.query.chars().count() >= MAX_LINE_CHARS {
                    return SessionEvent::Ignored;
                }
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
