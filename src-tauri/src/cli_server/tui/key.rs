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

/// Decode the part of a CSI sequence after `ESC [`: parameter bytes, then one
/// final byte. Returns the key and how many bytes belong to it. The whole
/// sequence is always taken, so that one for a key we do not know (Page Up,
/// Ctrl+arrow, a paste marker) is not typed into the line.
fn decode_csi(rest: &[u8]) -> (Key, usize) {
    let params = rest
        .iter()
        .take_while(|b| (0x20..=0x3f).contains(*b))
        .count();
    let Some(last @ 0x40..=0x7e) = rest.get(params) else {
        return (Key::Unknown, params); // cut short, or not a CSI sequence
    };
    let key = match (&rest[..params], last) {
        (b"", b'D') => Key::Left,
        (b"", b'C') => Key::Right,
        (b"", b'Z') => Key::BackTab,
        (b"", b'H') | (b"1" | b"7", b'~') => Key::CtrlA, // Home
        (b"", b'F') | (b"4" | b"8", b'~') => Key::CtrlE, // End
        (b"3", b'~') => Key::Delete,
        _ => Key::Unknown,
    };
    (key, params + 1)
}

/// How many bytes at the end of `bytes` begin a UTF-8 character that is not
/// complete yet (0 to 3). Bytes that can never become one do not count.
fn incomplete_utf8_tail(bytes: &[u8]) -> usize {
    (1..=bytes.len().min(3))
        .find(|n| {
            std::str::from_utf8(&bytes[bytes.len() - n..])
                .is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none())
        })
        .unwrap_or(0)
}

/// `carry` plus the bytes of one more read, up to the last whole character. The
/// rest goes back into `carry` for the read after it.
pub fn whole_chars(carry: &mut Vec<u8>, read: &[u8]) -> Vec<u8> {
    let mut chunk = std::mem::take(carry);
    chunk.extend_from_slice(read);
    *carry = chunk.split_off(chunk.len() - incomplete_utf8_tail(&chunk));
    chunk
}

/// Decode a chunk of raw terminal bytes into zero or more [`Key`]s.
///
/// This is a best-effort decoder over whatever bytes happen to be available
/// in one read — it does not buffer partial escape sequences across calls (a
/// split character is the caller's job, see [`whole_chars`]).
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
                // Escape sequence: CSI (`ESC [ ...`), SS3 (`ESC O <letter>`,
                // F1-F4 and Home/End in some terminals) or `ESC <letter>`
                // (Alt+letter, sent by most terminals as "meta sends escape").
                if i + 2 < bytes.len() && bytes[i + 1] == b'[' {
                    let (key, len) = decode_csi(&bytes[i + 2..]);
                    keys.push(key);
                    i += 2 + len;
                } else if i + 2 < bytes.len()
                    && bytes[i + 1] == b'O'
                    && (0x40..=0x7e).contains(&bytes[i + 2])
                {
                    keys.push(match bytes[i + 2] {
                        b'H' => Key::CtrlA,
                        b'F' => Key::CtrlE,
                        _ => Key::Unknown,
                    });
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
