//! Line-edit operations (EH-0009 bite 3): Ctrl+A/E/U/K/W, Alt+B/F over
//! the pure `LineBuffer`/`TuiSession` state machine — no socket, no tty.

use super::history::history_search_before;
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
fn decode_keys_takes_a_whole_escape_sequence() {
    for (seq, want) in [
        ("\x1b[3~", Key::Delete),
        ("\x1b[H", Key::CtrlA),
        ("\x1b[1~", Key::CtrlA),
        ("\x1b[7~", Key::CtrlA),
        ("\x1bOH", Key::CtrlA),
        ("\x1b[F", Key::CtrlE),
        ("\x1b[4~", Key::CtrlE),
        ("\x1b[8~", Key::CtrlE),
        ("\x1bOF", Key::CtrlE),
        ("\x1b[D", Key::Left),
        ("\x1b[C", Key::Right),
        ("\x1b[A", Key::Unknown),
        ("\x1b[5~", Key::Unknown),
        ("\x1b[1;5D", Key::Unknown),
        ("\x1b[200~", Key::Unknown),
        ("\x1bOP", Key::Unknown),
    ] {
        let line = format!("a{seq}b");
        let got = decode_keys(line.as_bytes());
        assert_eq!(got, vec![Key::Char('a'), want, Key::Char('b')], "{seq:?}");
    }
    // Cut short at the end of the chunk, or broken off by another key.
    assert_eq!(decode_keys(b"\x1b[1;5"), vec![Key::Unknown]);
    assert_eq!(decode_keys(b"\x1b[1\x03"), vec![Key::Unknown, Key::CtrlC]);
}

#[test]
fn a_character_split_between_two_reads_is_kept() {
    let text = "a\u{e9}\u{65e5}\u{1f600}b"; // 1-, 2-, 3- and 4-byte characters
    let whole = decode_keys(text.as_bytes());
    for cut in 0..=text.len() {
        let mut carry = Vec::new();
        let mut keys = decode_keys(&whole_chars(&mut carry, &text.as_bytes()[..cut]));
        assert!(carry.len() < 4);
        keys.extend(decode_keys(&whole_chars(
            &mut carry,
            &text.as_bytes()[cut..],
        )));
        assert_eq!(keys, whole, "cut at {cut}");
        assert!(carry.is_empty());
    }
    // One byte at a time, and bytes no character starts with are not held.
    let mut carry = Vec::new();
    let keys: Vec<Key> = text
        .bytes()
        .flat_map(|b| decode_keys(&whole_chars(&mut carry, &[b])))
        .collect();
    assert_eq!(keys, whole);
    for bad in [&b"a\xff"[..], b"a\xa9", b"\xc3\x28", b"\xe6\x97\xa5\xa5"] {
        assert_eq!(whole_chars(&mut carry, bad), bad);
        assert!(carry.is_empty());
    }
}

/// Type `line`, press Tab `tabs` times, return the line.
fn completed(line: &str, files: &[&str], tabs: usize) -> String {
    let src = CandidateSources {
        commands: vec!["toggle-bold".into()],
        files: files.iter().map(|f| f.to_string()).collect(),
        vaults: Vec::new(),
    };
    let mut session = TuiSession::new();
    for c in line.chars() {
        session.apply(Key::Char(c));
    }
    for _ in 0..tabs {
        session.cycle_completion(&src, true);
    }
    assert_eq!(session.buffer().cursor(), session.buffer().len());
    session.buffer().as_str()
}

#[test]
fn tab_completes_the_value_after_a_key_and_quotes_names_with_spaces() {
    let files = ["Notes/My note.md", "Notes/B.md"];
    let first = "file=\"Notes/My note.md\"";
    assert_eq!(completed("file=No", &files, 1), first);
    assert_eq!(completed("file=No", &files, 2), "file=Notes/B.md");
    assert_eq!(completed("file=No", &files, 3), first);
    // An opening quote already typed, also with a space behind it.
    assert_eq!(completed("file=\"No", &files, 1), first);
    assert_eq!(completed("file=\"Notes/My n", &files, 1), first);
    assert_eq!(
        completed("vault=x file=No", &files, 1),
        format!("vault=x {first}")
    );
    // The completed line is one token again when it is run.
    assert_eq!(crate::cli::split_line(first).len(), 1);
    // Without a key it completes the bare word, as before.
    assert_eq!(completed("tog", &files, 1), "toggle-bold");
    assert_eq!(completed("Notes/B", &files, 1), "Notes/B.md");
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

#[test]
fn line_and_history_are_capped() {
    let mut session = TuiSession::new();
    for _ in 0..(super::buffer::MAX_LINE_CHARS + 50) {
        session.apply(Key::Char('x'));
    }
    assert_eq!(session.buffer().len(), super::buffer::MAX_LINE_CHARS);

    let mut session = TuiSession::new();
    for i in 0..(super::session::MAX_HISTORY + 5) {
        for c in format!("cmd {i}").chars() {
            session.apply(Key::Char(c));
        }
        session.apply(Key::Enter);
    }
    let h = session.history();
    assert_eq!(h.len(), super::session::MAX_HISTORY);
    assert_eq!(
        h.first().map(String::as_str),
        Some("cmd 5"),
        "oldest drop first"
    );
    assert_eq!(
        h.last().map(String::as_str),
        Some(format!("cmd {}", super::session::MAX_HISTORY + 4).as_str())
    );
}
