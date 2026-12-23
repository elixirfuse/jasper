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

/// ANSI escape sequences and terminal control codes for rendering and cursor manipulation.
pub mod ansi;
/// Text input line buffer with support for cursor movement, deletion, and editing operations.
pub mod buffer;
/// Command history tracking and prefix-based history search.
pub mod history;
/// Terminal key code decoding from raw byte streams.
pub mod key;
/// State machine managing the interactive TUI session, combining input handling and rendering.
pub mod session;

pub use buffer::LineBuffer;
pub use history::{history_search, HistoryMatch};
pub use key::{decode_keys, whole_chars, Key};
pub use session::{SessionEvent, TuiSession};

#[cfg(test)]
mod tests;
