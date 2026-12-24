//! File-name sanitization, frontmatter serialization, and path helpers
//! shared by importers (port of the reference `util.ts`).
//!
//! A name coming from an imported note crosses this module on its way to a
//! vault path: control characters are dropped, the text is composed to NFC,
//! separators and characters that would break links are removed, Windows
//! reserved names are rejected, and the result is cut to a byte budget that
//! leaves room for `.md` and collision suffixes. `sanitize_file_path` applies
//! the same rules per segment and, on Windows, spends the whole-path budget
//! cumulatively.

use crate::yaml;

// ---------------------------------------------------------------------------
// Minimal NFC composition
// ---------------------------------------------------------------------------

/// Compose to NFC where the standard library has no table-backed support:
/// Hangul syllables (algorithmic) plus the common Latin precomposed forms.
/// Full Unicode NFC needs a normalization crate this crate does not carry;
/// sequences outside these tables are left decomposed (composition only ever
/// merges characters, so the result stays valid text). This matters because
/// a composed name measures and compares the same way the vault sees it.
pub(crate) fn compose_nfc(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut starter: Option<char> = None;
    for c in input.chars() {
        match starter {
            Some(s) => match compose_pair(s, c) {
                Some(joined) => starter = Some(joined),
                None => {
                    out.push(s);
                    starter = Some(c);
                }
            },
            None => starter = Some(c),
        }
    }
    if let Some(s) = starter {
        out.push(s);
    }
    out
}

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;

fn compose_pair(a: char, b: char) -> Option<char> {
    let (av, bv) = (a as u32, b as u32);
    // LV syllable + T jamo
    if (S_BASE..S_BASE + 11172).contains(&av)
        && (av - S_BASE).is_multiple_of(28)
        && (T_BASE + 1..=T_BASE + 28).contains(&bv)
    {
        return char::from_u32(av + (bv - T_BASE));
    }
    // L jamo + V jamo
    if (L_BASE..L_BASE + 19).contains(&av) && (V_BASE..V_BASE + 21).contains(&bv) {
        return char::from_u32(S_BASE + ((av - L_BASE) * 21 + (bv - V_BASE)) * 28);
    }
    compose_latin(a, b)
}

/// Canonical single-mark compositions for the common Latin ranges:
/// `(base, composed)` pairs per combining mark. `rustfmt::skip` keeps each
/// table on a handful of lines.
#[rustfmt::skip]
const GRAVE: &[(char, char)] = &[
    ('A', '\u{C0}'), ('E', '\u{C8}'), ('I', '\u{CC}'), ('O', '\u{D2}'), ('U', '\u{D9}'),
    ('a', '\u{E0}'), ('e', '\u{E8}'), ('i', '\u{EC}'), ('o', '\u{F2}'), ('u', '\u{F9}'),
    ('N', '\u{1F8}'), ('n', '\u{1F9}'), ('W', '\u{1E80}'), ('w', '\u{1E81}'),
    ('Y', '\u{1EF2}'), ('y', '\u{1EF3}'),
];
#[rustfmt::skip]
const ACUTE: &[(char, char)] = &[
    ('A', '\u{C1}'), ('E', '\u{C9}'), ('I', '\u{CD}'), ('O', '\u{D3}'), ('U', '\u{DA}'),
    ('Y', '\u{DD}'), ('a', '\u{E1}'), ('e', '\u{E9}'), ('i', '\u{ED}'), ('o', '\u{F3}'),
    ('u', '\u{FA}'), ('y', '\u{FD}'), ('C', '\u{106}'), ('c', '\u{107}'), ('G', '\u{1F4}'),
    ('g', '\u{1F5}'), ('K', '\u{1E30}'), ('k', '\u{1E31}'), ('L', '\u{139}'), ('l', '\u{13A}'),
    ('M', '\u{1E3E}'), ('m', '\u{1E3F}'), ('N', '\u{143}'), ('n', '\u{144}'),
    ('P', '\u{1E54}'), ('p', '\u{1E55}'), ('R', '\u{154}'), ('r', '\u{155}'), ('S', '\u{15A}'),
    ('s', '\u{15B}'), ('W', '\u{1E82}'), ('w', '\u{1E83}'), ('Z', '\u{179}'), ('z', '\u{17A}'),
    ('\u{C5}', '\u{1FA}'), ('\u{E5}', '\u{1FB}'),
];
#[rustfmt::skip]
const CIRCUMFLEX: &[(char, char)] = &[
    ('A', '\u{C2}'), ('E', '\u{CA}'), ('I', '\u{CE}'), ('O', '\u{D4}'), ('U', '\u{DB}'),
    ('a', '\u{E2}'), ('e', '\u{EA}'), ('i', '\u{EE}'), ('o', '\u{F4}'), ('u', '\u{FB}'),
    ('C', '\u{108}'), ('c', '\u{109}'), ('G', '\u{11C}'), ('g', '\u{11D}'), ('H', '\u{124}'),
    ('h', '\u{125}'), ('J', '\u{134}'), ('j', '\u{135}'), ('S', '\u{15C}'), ('s', '\u{15D}'),
    ('W', '\u{174}'), ('w', '\u{175}'), ('Y', '\u{176}'), ('y', '\u{177}'), ('Z', '\u{1E90}'),
    ('z', '\u{1E91}'),
];
#[rustfmt::skip]
const TILDE: &[(char, char)] = &[
    ('A', '\u{C3}'), ('a', '\u{E3}'), ('I', '\u{128}'), ('i', '\u{129}'), ('N', '\u{D1}'),
    ('n', '\u{F1}'), ('O', '\u{D5}'), ('o', '\u{F5}'), ('U', '\u{168}'), ('u', '\u{169}'),
    ('V', '\u{1E7C}'), ('v', '\u{1E7D}'), ('Y', '\u{1EF8}'), ('y', '\u{1EF9}'),
];
#[rustfmt::skip]
const MACRON: &[(char, char)] = &[
    ('A', '\u{100}'), ('a', '\u{101}'), ('E', '\u{112}'), ('e', '\u{113}'), ('I', '\u{12A}'),
    ('i', '\u{12B}'), ('O', '\u{14C}'), ('o', '\u{14D}'), ('U', '\u{16A}'), ('u', '\u{16B}'),
    ('Y', '\u{232}'), ('y', '\u{233}'),
];
#[rustfmt::skip]
const BREVE: &[(char, char)] = &[
    ('A', '\u{102}'), ('a', '\u{103}'), ('E', '\u{114}'), ('e', '\u{115}'), ('G', '\u{11E}'),
    ('g', '\u{11F}'), ('I', '\u{12C}'), ('i', '\u{12D}'), ('O', '\u{14E}'), ('o', '\u{14F}'),
    ('U', '\u{16C}'), ('u', '\u{16D}'),
];
#[rustfmt::skip]
const DOT_ABOVE: &[(char, char)] = &[
    ('A', '\u{226}'), ('a', '\u{227}'), ('B', '\u{1E02}'), ('b', '\u{1E03}'), ('C', '\u{10A}'),
    ('c', '\u{10B}'), ('D', '\u{1E0A}'), ('d', '\u{1E0B}'), ('E', '\u{116}'), ('e', '\u{117}'),
    ('F', '\u{1E1E}'), ('f', '\u{1E1F}'), ('G', '\u{120}'), ('g', '\u{121}'),
    ('H', '\u{1E22}'), ('h', '\u{1E23}'), ('I', '\u{130}'), ('M', '\u{1E40}'),
    ('m', '\u{1E41}'), ('N', '\u{1E44}'), ('n', '\u{1E45}'), ('O', '\u{22E}'),
    ('o', '\u{22F}'), ('P', '\u{1E56}'), ('p', '\u{1E57}'), ('R', '\u{1E58}'),
    ('r', '\u{1E59}'), ('S', '\u{1E60}'), ('s', '\u{1E61}'), ('T', '\u{1E6A}'),
    ('t', '\u{1E6B}'), ('W', '\u{1E86}'), ('w', '\u{1E87}'), ('X', '\u{1E8A}'),
    ('x', '\u{1E8B}'), ('Y', '\u{1E8E}'), ('y', '\u{1E8F}'), ('Z', '\u{17B}'),
    ('z', '\u{17C}'),
];
#[rustfmt::skip]
const DIAERESIS: &[(char, char)] = &[
    ('A', '\u{C4}'), ('a', '\u{E4}'), ('E', '\u{CB}'), ('e', '\u{EB}'), ('H', '\u{1E26}'),
    ('h', '\u{1E27}'), ('I', '\u{CF}'), ('i', '\u{EF}'), ('O', '\u{D6}'), ('o', '\u{F6}'),
    ('U', '\u{DC}'), ('u', '\u{FC}'), ('W', '\u{1E84}'), ('w', '\u{1E85}'), ('X', '\u{1E8C}'),
    ('x', '\u{1E8D}'), ('Y', '\u{DD}'), ('y', '\u{FF}'), ('t', '\u{1E97}'),
];
#[rustfmt::skip]
const RING_ABOVE: &[(char, char)] = &[
    ('A', '\u{C5}'), ('a', '\u{E5}'), ('U', '\u{16E}'), ('u', '\u{16F}'), ('w', '\u{1E98}'),
    ('y', '\u{1E99}'),
];
#[rustfmt::skip]
const DOUBLE_ACUTE: &[(char, char)] = &[
    ('O', '\u{150}'), ('o', '\u{151}'), ('U', '\u{170}'), ('u', '\u{171}'),
];
#[rustfmt::skip]
const CARON: &[(char, char)] = &[
    ('A', '\u{1CD}'), ('a', '\u{1CE}'), ('C', '\u{10C}'), ('c', '\u{10D}'), ('D', '\u{10E}'),
    ('d', '\u{10F}'), ('E', '\u{11A}'), ('e', '\u{11B}'), ('G', '\u{1E6}'), ('g', '\u{1E7}'),
    ('H', '\u{21E}'), ('h', '\u{21F}'), ('I', '\u{1CF}'), ('i', '\u{1D0}'), ('K', '\u{1E8}'),
    ('k', '\u{1E9}'), ('L', '\u{13D}'), ('l', '\u{13E}'), ('N', '\u{147}'), ('n', '\u{148}'),
    ('O', '\u{1D1}'), ('o', '\u{1D2}'), ('R', '\u{158}'), ('r', '\u{159}'), ('S', '\u{160}'),
    ('s', '\u{161}'), ('T', '\u{164}'), ('t', '\u{165}'), ('U', '\u{1D3}'), ('u', '\u{1D4}'),
    ('Z', '\u{17D}'), ('z', '\u{17E}'),
];
#[rustfmt::skip]
const CEDILLA: &[(char, char)] = &[
    ('C', '\u{C7}'), ('c', '\u{E7}'), ('D', '\u{1E10}'), ('d', '\u{1E11}'), ('G', '\u{122}'),
    ('g', '\u{123}'), ('H', '\u{1E28}'), ('h', '\u{1E29}'), ('K', '\u{136}'), ('k', '\u{137}'),
    ('L', '\u{13B}'), ('l', '\u{13C}'), ('N', '\u{145}'), ('n', '\u{146}'), ('R', '\u{156}'),
    ('r', '\u{157}'), ('S', '\u{15E}'), ('s', '\u{15F}'), ('T', '\u{162}'), ('t', '\u{163}'),
];
#[rustfmt::skip]
const OGONEK: &[(char, char)] = &[
    ('A', '\u{104}'), ('a', '\u{105}'), ('E', '\u{118}'), ('e', '\u{119}'), ('I', '\u{12E}'),
    ('i', '\u{12F}'), ('O', '\u{1EA}'), ('o', '\u{1EB}'), ('U', '\u{172}'), ('u', '\u{173}'),
];

/// Canonical single-mark composition for the common Latin ranges.
fn compose_latin(a: char, b: char) -> Option<char> {
    let table = match b {
        '\u{0300}' => GRAVE,
        '\u{0301}' => ACUTE,
        '\u{0302}' => CIRCUMFLEX,
        '\u{0303}' => TILDE,
        '\u{0304}' => MACRON,
        '\u{0306}' => BREVE,
        '\u{0307}' => DOT_ABOVE,
        '\u{0308}' => DIAERESIS,
        '\u{030A}' => RING_ABOVE,
        '\u{030B}' => DOUBLE_ACUTE,
        '\u{030C}' => CARON,
        '\u{0327}' => CEDILLA,
        '\u{0328}' => OGONEK,
        _ => return None,
    };
    table
        .iter()
        .find(|(base, _)| *base == a)
        .map(|(_, composed)| *composed)
}

// ---------------------------------------------------------------------------
// Name tidying
// ---------------------------------------------------------------------------

/// Strip C0 and C1 control characters from a name.
pub fn strip_control_characters(name: &str) -> String {
    name.chars()
        .filter(|c| {
            let code = *c as u32;
            !(code <= 0x1f || (0x80..=0x9f).contains(&code))
        })
        .collect()
}

/// Windows reserved device names: the whole name must be one of these (an
/// extension after them still counts), not merely contain one — `^(con|prn|
/// aux|nul|com[0-9]|lpt[0-9])(\..*)?$` case-insensitively.
fn is_windows_reserved(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    // The reserved stems are ASCII, so a name whose third byte is not a
    // char boundary cannot be one (the source regex anchors on code units
    // the same way).
    if bytes.len() < 3 || !lower.is_char_boundary(3) {
        return false;
    }
    let stem = &lower[..3];
    let digit_tail =
        matches!(stem, "com" | "lpt") && bytes.get(3).is_some_and(|b| b.is_ascii_digit());
    if !matches!(stem, "con" | "prn" | "aux" | "nul") && !digit_tail {
        return false;
    }
    // "com"/"lpt" consume their digit too; "com" with no digit is not reserved.
    let consumed = if digit_tail { 4 } else { 3 };
    if lower.len() < consumed {
        return false;
    }
    // `(\..*)?` after the reserved stem: nothing, or a dot-led remainder.
    let rest = &lower[consumed..];
    rest.is_empty() || rest.starts_with('.')
}

/// The five tidying rules from the reference implementation, in the same
/// order (order matters: e.g. `.con` sheds its dot last and comes out as
/// `con`, matching the source behavior; `sanitize_file_name_for` re-checks
/// the result so such a name still never reaches the vault).
fn tidy_name(name: &str) -> String {
    // A name that is entirely dots is dropped.
    if !name.is_empty() && name.chars().all(|c| c == '.') {
        return String::new();
    }
    // Trailing dots and spaces would be stripped by Windows anyway.
    let s = name.trim_end_matches(['.', ' ']);
    // Windows reserved names do not survive at all.
    if is_windows_reserved(s) {
        return String::new();
    }
    // Characters that interfere with links: [ ] # | ^
    let s: String = s
        .chars()
        .filter(|c| !matches!(c, '[' | ']' | '#' | '|' | '^'))
        .collect();
    // A name left starting with a dot (or whitespace) never enters the
    // vault's index, so strip the whole leading run.
    s.trim_start_matches(|c: char| c == '.' || c.is_whitespace())
        .to_string()
}

// ---------------------------------------------------------------------------
// Length budgets
// ---------------------------------------------------------------------------

/// Leave room below common 255-byte limits for extensions and suffixes.
const MAX_NAME_BYTES: usize = 240;
/// Reserve 100 characters of Windows' path limit for the vault's location.
const WINDOWS_PATH_CHARS: usize = 160;
/// Leave room for `.md` and collision suffixes such as ` 99`.
const NAME_TAIL_CHARS: usize = 8;
/// Keep names readable when the parent path already exceeds the budget.
const MIN_NAME_CHARS: usize = 24;

fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// How many name characters the Windows whole-path budget still allows.
/// Windows counts UTF-16 units, so the parent path is measured the same way.
fn chars_available(parent_path: &str, is_windows: bool) -> usize {
    if !is_windows {
        return usize::MAX;
    }
    let used = if parent_path.is_empty() {
        0
    } else {
        utf16_len(parent_path) + 1
    };
    MIN_NAME_CHARS.max(WINDOWS_PATH_CHARS.saturating_sub(used + NAME_TAIL_CHARS))
}

/// Whether the folder a note lands in can decide where `name` is cut.
pub(crate) fn name_depends_on_folder(name: &str) -> bool {
    windows_paths() && utf16_len(name) > MIN_NAME_CHARS
}

/// Cut a name to a UTF-16 character budget and a UTF-8 byte budget without
/// splitting a character, then prefer ending at a space when the cut lands
/// past the halfway mark.
fn limit_name_length(name: &str, max_chars: usize) -> String {
    limit_name(name, MAX_NAME_BYTES, max_chars)
}

/// Longest extension, dot included, kept when a file name is cut. Anything
/// longer after a dot is part of the name.
const MAX_KEPT_EXTENSION_BYTES: usize = 16;

/// [`limit_name_length`] for a file whose type is in its name: the stem is
/// cut, the extension stays, or a long-named PDF opens as nothing.
fn limit_file_name_length(name: &str, max_chars: usize) -> String {
    let limited = limit_name_length(name, max_chars);
    if limited == name {
        return limited;
    }
    let extension = match name.rfind('.') {
        Some(at) if at > 0 && name.len() - at <= MAX_KEPT_EXTENSION_BYTES => &name[at..],
        _ => return limited,
    };
    let stem = limit_name(
        &name[..name.len() - extension.len()],
        MAX_NAME_BYTES - extension.len(),
        max_chars.saturating_sub(utf16_len(extension)),
    );
    format!("{}{extension}", stem.trim_end_matches(['.', ' ']))
}

fn limit_name(name: &str, max_bytes: usize, max_chars: usize) -> String {
    // Cheap accept: at most four bytes per char, so a small char count
    // implies the byte budget; otherwise measure actual bytes.
    let units = utf16_len(name);
    if units <= max_chars && (name.chars().count() * 4 <= max_bytes || name.len() <= max_bytes) {
        return name.to_string();
    }
    // Iterating by char keeps multi-byte characters intact.
    let mut truncated = String::new();
    let mut bytes = 0usize;
    let mut kept_units = 0usize;
    for c in name.chars() {
        let size = c.len_utf8();
        if bytes + size > max_bytes || kept_units + c.len_utf16() > max_chars {
            break;
        }
        truncated.push(c);
        bytes += size;
        kept_units += c.len_utf16();
    }
    // Prefer cutting at a space rather than mid-word, when reasonable.
    if let Some(space_byte) = truncated.rfind(' ') {
        let total = utf16_len(&truncated);
        let before_space = utf16_len(&truncated[..space_byte]);
        if before_space > total / 2 {
            truncated.truncate(space_byte);
        }
    }
    truncated
}

// ---------------------------------------------------------------------------
// Sanitization
// ---------------------------------------------------------------------------

/// Whether names are cut to Windows' whole-path limit.
fn windows_paths() -> bool {
    #[cfg(test)]
    if FORCE_WINDOWS_PATHS.get() {
        return true;
    }
    cfg!(windows)
}

#[cfg(test)]
thread_local! {
    static FORCE_WINDOWS_PATHS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run a whole importer under the Windows limit on any system.
#[cfg(test)]
pub(crate) fn with_windows_paths<T>(run: impl FnOnce() -> T) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            FORCE_WINDOWS_PATHS.set(false);
        }
    }
    let _reset = Reset;
    FORCE_WINDOWS_PATHS.set(true);
    run()
}

/// Sanitize a single file-name component for the destination vault, using
/// the Windows whole-path budget on Windows builds. Empty or fully
/// sanitized names become `Untitled`.
pub fn sanitize_file_name(name: &str, parent_path: &str) -> String {
    sanitize_file_name_for(name, parent_path, windows_paths())
}

/// Like [`sanitize_file_name`] with an explicit platform, so hosts that know
/// their target filesystem better than the build can decide.
pub fn sanitize_file_name_for(name: &str, parent_path: &str, is_windows: bool) -> String {
    sanitize_name(name, parent_path, is_windows, limit_name_length)
}

/// Like [`sanitize_file_name`] for the full name of an attachment: a name
/// too long for the vault is cut before its extension.
pub(crate) fn sanitize_attachment_name(name: &str, parent_path: &str) -> String {
    sanitize_attachment_name_for(name, parent_path, windows_paths())
}

/// Like [`sanitize_attachment_name`] with an explicit platform.
pub(crate) fn sanitize_attachment_name_for(
    name: &str,
    parent_path: &str,
    is_windows: bool,
) -> String {
    sanitize_name(name, parent_path, is_windows, limit_file_name_length)
}

fn sanitize_name(
    name: &str,
    parent_path: &str,
    is_windows: bool,
    limit: fn(&str, usize) -> String,
) -> String {
    let cleaned = clean_name(name);
    // Reapply the tidying rules after truncation: cutting can leave a
    // trailing space or expose a reserved name.
    let limited = limit(&cleaned, chars_available(parent_path, is_windows));
    let sanitized = if limited == cleaned {
        cleaned
    } else {
        tidy_name(&limited)
    };
    // A name with nothing usable falls back to a default so no `.md`-only
    // or all-space file or folder is ever created.
    // `tidy_name` drops link characters and leading dots AFTER its trailing-
    // dot and reserved-name checks, so those steps can expose either again
    // (`Notes.#` -> `Notes.`, `con#` -> `con`). Re-apply both at the end.
    let trimmed = sanitized
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace())
        .trim_start();
    if trimmed.is_empty() || is_windows_reserved(trimmed) {
        "Untitled".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Compose to NFC first so the name measures and compares the way the vault
/// sees it, then replace separators with dashes and drop characters no
/// filesystem accepts.
fn clean_name(name: &str) -> String {
    tidy_name(&strip_control_characters(
        &compose_nfc(name)
            .chars()
            .map(|c| if c == '/' || c == '\\' { '-' } else { c })
            .filter(|c| !matches!(c, '?' | '<' | '>' | ':' | '*' | '"'))
            .collect::<String>(),
    ))
}

/// Whether [`sanitize_file_name`] cuts `name` short to fit the length limits
/// or finds nothing usable in it (as opposed to only dropping characters a
/// file name cannot hold).
pub(crate) fn file_name_is_cut(name: &str, parent_path: &str) -> bool {
    let cleaned = clean_name(name);
    cleaned.is_empty()
        || limit_name_length(&cleaned, chars_available(parent_path, windows_paths())) != cleaned
}

/// Sanitize a multi-segment path, applying [`sanitize_file_name`] per
/// component. `parent_path` counts toward Windows' whole-path budget but is
/// not sanitized or returned.
pub fn sanitize_file_path(path: &str, parent_path: &str) -> String {
    sanitize_file_path_for(path, parent_path, windows_paths())
}

/// Like [`sanitize_file_path`] with an explicit platform.
pub fn sanitize_file_path_for(path: &str, parent_path: &str, is_windows: bool) -> String {
    // The budget is spent cumulatively: every segment is measured against
    // the folder path built before it.
    let mut built = parent_path.to_string();
    let mut sanitized = String::new();
    for segment in path.split('/') {
        if segment.trim().is_empty() {
            continue;
        }
        let name = sanitize_file_name_for(segment, &built, is_windows);
        built = if built.is_empty() {
            name.clone()
        } else {
            format!("{built}/{name}")
        };
        sanitized = if sanitized.is_empty() {
            name
        } else {
            format!("{sanitized}/{name}")
        };
    }
    sanitized
}

/// Get a free name, appending ` 1`, ` 2`, etc. before the extension while
/// `is_taken` reports collisions (port of `availableFileName`).
pub fn available_file_name(name: &str, mut is_taken: impl FnMut(&str) -> bool) -> String {
    if !is_taken(name) {
        return name.to_string();
    }
    let (base, extension) = match name.rfind('.') {
        Some(idx) if idx > 0 => (&name[..idx], &name[idx..]),
        _ => (name, ""),
    };
    // Bounded (the reference loops unboundedly); 100k collisions in one
    // folder is not a real import, and a deterministic fallback keeps
    // hostile sources from spinning forever.
    for index in 1..100_000u32 {
        let candidate = format!("{base} {index}{extension}");
        if !is_taken(&candidate) {
            return candidate;
        }
    }
    name.to_string()
}

// ---------------------------------------------------------------------------
// Frontmatter
// ---------------------------------------------------------------------------

/// Split a leading `---\n...\n---` frontmatter block off a note, parsing the
/// YAML into a JSON object map. Returns `None` when there is no block, the
/// block is empty, or it parses to anything other than a mapping.
pub fn parse_front_matter_block(
    content: &str,
) -> Option<(serde_json::Map<String, serde_json::Value>, String)> {
    let rest = content
        .strip_prefix("---\r\n")
        .or_else(|| content.strip_prefix("---\n"))?;
    let end = rest.find("\n---")?;
    let block = rest[..end].strip_suffix('\r').unwrap_or(&rest[..end]);
    let after = &rest[end + 4..];
    let after = after.strip_prefix('\r').unwrap_or(after);
    let after = after.strip_prefix('\n').unwrap_or(after);
    let parsed = yaml::parse_yaml(block)?;
    let map = yaml::yaml_to_json_map(&parsed)?;
    Some((map, after.to_string()))
}

/// Serialize a frontmatter map to a `---\n...\n---\n` block (with the
/// trailing newline; append the body after it). An empty map serializes to
/// nothing at all.
pub fn serialize_front_matter(map: &serde_json::Map<String, serde_json::Value>) -> String {
    if map.is_empty() {
        return String::new();
    }
    let yaml_value = yaml::Yaml::from_json_map(map.clone());
    format!("---\n{}\n---\n", yaml::emit_document(&yaml_value))
}

/// Merge `extra` entries into an existing frontmatter map (extra wins).
pub fn merge_front_matter(
    base: &mut serde_json::Map<String, serde_json::Value>,
    extra: serde_json::Map<String, serde_json::Value>,
) {
    for (k, v) in extra {
        base.insert(k, v);
    }
}

// ---------------------------------------------------------------------------
// Misc helpers (kept crate API)
// ---------------------------------------------------------------------------

/// First non-empty line of a text block, trimmed; used for title inference.
pub fn first_nonempty_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|l| !l.is_empty())
}

/// Remove the leading `# heading` line if the first line is one; returns
/// `(heading_text, remaining_body)`.
pub fn strip_leading_heading(text: &str) -> Option<(String, String)> {
    let trimmed = text.trim_start();
    let rest = trimmed.strip_prefix("# ")?;
    let (heading, body) = rest.split_once('\n').unwrap_or((rest, ""));
    Some((heading.trim().to_string(), body.to_string()))
}

/// A stable identifier for an imported entity: content hash and counter, not
/// randomness, so runs are reproducible.
pub fn gen_uid(seed: &str, counter: u64) -> String {
    // FNV-1a 64-bit; sufficient for stable import ids, not for secrets.
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in seed.bytes().chain(counter.to_le_bytes()) {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// A short hex id of `length` characters (port of `genUid`, which draws
/// random hex digits). Uniqueness-grade, not crypto-grade, matching the
/// source's use of Math.random; seeded from clock and process id, with a
/// process-lifetime counter so rapid calls never collide.
pub fn gen_uid_random(length: usize) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static UID_COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut st = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
        ^ ((std::process::id() as u64) << 32)
        ^ UID_COUNTER
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut out = String::with_capacity(length);
    while out.len() < length {
        // SplitMix64
        st = st.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = st;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        out.push_str(&format!("{z:016x}"));
    }
    out.truncate(length);
    out
}

/// Punctuation the vault rejects in tags; tags may use any script.
fn is_illegal_tag_char(c: char) -> bool {
    matches!(c,
        '\u{2000}'..='\u{206F}' | '\u{2E00}'..='\u{2E7F}'
        | '\'' | '!' | '"' | '#' | '$' | '%' | '&' | '(' | ')' | '*'
        | '+' | ',' | '.' | ':' | ';' | '<' | '=' | '>' | '?' | '@'
        | '^' | '`' | '{' | '|' | '}' | '~' | '[' | ']' | '\\'
    )
}

/// Clean a value into a tag: one leading `#` goes, and punctuation that
/// would break tag parsing is removed (or replaced).
pub fn sanitize_tag(name: &str, replacement: &str) -> String {
    let stripped = name.strip_prefix('#').unwrap_or(name);
    stripped
        .chars()
        .flat_map(|c| {
            if is_illegal_tag_char(c) {
                replacement.chars().collect::<Vec<char>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

/// `${count} ${noun}` with a plural `s` when count != 1.
pub fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

/// A usable extension from a filename, without its leading dot.
pub fn extension_from_name(name: &str) -> Option<&str> {
    // Match `\.([^\s\\/]+)$`: a last dot-separated run with no whitespace
    // or separators in it.
    let idx = name.rfind('.')?;
    let ext = &name[idx + 1..];
    if ext.is_empty()
        || ext
            .chars()
            .any(|c| c.is_whitespace() || c == '/' || c == '\\')
    {
        return None;
    }
    // The extension must actually be a suffix run of the name.
    Some(ext)
}

/// Sniff a media/document extension from magic bytes; used to restore
/// extensions the source dropped.
pub fn extension_from_bytes(bytes: &[u8]) -> Option<&'static str> {
    let at = |i: usize, sig: &[u8]| bytes.get(i..i + sig.len()) == Some(sig);
    let tag = |i: usize| {
        bytes
            .get(i..i + 4)
            .and_then(|s| std::str::from_utf8(s).ok())
            .unwrap_or("")
    };

    if at(0, &[0x89, 0x50, 0x4e, 0x47]) {
        return Some("png");
    }
    if at(0, &[0xff, 0xd8, 0xff]) {
        return Some("jpg");
    }
    if at(0, b"GIF8") {
        return Some("gif");
    }
    if at(0, b"%PDF") {
        return Some("pdf");
    }
    if at(0, &[0x49, 0x49, 0x2a, 0x00]) || at(0, &[0x4d, 0x4d, 0x00, 0x2a]) {
        return Some("tiff");
    }
    if at(0, b"BM") {
        return Some("bmp");
    }
    if at(0, &[0x1f, 0x8b]) {
        return Some("gz");
    }
    if at(0, b"ID3") {
        return Some("mp3");
    }
    if tag(0) == "RIFF" {
        if tag(8) == "WEBP" {
            return Some("webp");
        }
        if tag(8) == "WAVE" {
            return Some("wav");
        }
    }
    if tag(4) == "ftyp" {
        // ISO base media files identify their format with a brand.
        let brand = tag(8);
        if brand.starts_with("avi") {
            return Some("avif");
        }
        if brand.starts_with("hei") || brand == "mif1" || brand == "msf1" {
            return Some("heic");
        }
        if brand.starts_with("qt") {
            return Some("mov");
        }
        return Some("mp4");
    }
    if at(0, &[0x50, 0x4b, 0x03, 0x04]) {
        return Some("zip");
    }
    None
}

/// Create a fresh, private scratch directory under the system temp dir for
/// a database snapshot. Names combine the pid, a process-wide counter, and
/// the clock: a timestamp alone collided across concurrent imports (macOS
/// clocks tick in microseconds), so one run read or deleted another's copy.
/// `create_dir` (not `create_dir_all`) fails on anything already at the
/// path, including a link planted in a shared `/tmp`, and the directory is
/// owner-only on Unix because it holds a copy of the user's notes.
#[cfg(feature = "sqlite")]
pub(crate) fn create_private_temp_dir(prefix: &str) -> std::io::Result<std::path::PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let mut last_err = None;
    for _ in 0..64 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}-{nanos}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        // Only the unix branch below mutates it.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last_err = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("no free temp directory name")))
}

/// Open an untrusted SQLite database read-only with defensive hardening so a
/// crafted file cannot trigger shadow-table corruption, writable-schema writes,
/// view/trigger/recursive-CTE DoS, arbitrary `ATTACH`, or unbounded allocations.
#[cfg(feature = "sqlite")]
pub(crate) fn open_untrusted_readonly(
    path: &std::path::Path,
) -> crate::error::Result<rusqlite::Connection> {
    use crate::error::ImportError;
    use rusqlite::config::DbConfig;
    use rusqlite::limits::Limit;
    use rusqlite::{Connection, OpenFlags};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut conn = Connection::open_with_flags(path, flags)
        .map_err(|e| ImportError::Database(e.to_string()))?;

    let db_err = |e: rusqlite::Error| ImportError::Database(e.to_string());
    // Defensive mode blocks corrupt shadow-table writes/memory corruption.
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
        .map_err(db_err)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false)
        .map_err(db_err)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)
        .map_err(db_err)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_FTS3_TOKENIZER, false)
        .map_err(db_err)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)
        .map_err(db_err)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_WRITABLE_SCHEMA, false)
        .map_err(db_err)?;

    conn.pragma_update(None, "trusted_schema", "OFF")
        .map_err(db_err)?;
    conn.pragma_update(None, "query_only", "ON")
        .map_err(db_err)?;
    conn.pragma_update(None, "cell_size_check", "ON")
        .map_err(db_err)?;
    conn.pragma_update(None, "mmap_size", 0).map_err(db_err)?;

    conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)
        .map_err(db_err)?;
    conn.set_limit(Limit::SQLITE_LIMIT_LENGTH, 64 * 1024 * 1024)
        .map_err(db_err)?;
    conn.set_limit(Limit::SQLITE_LIMIT_VDBE_OP, 50_000_000)
        .map_err(db_err)?;

    // Progress interrupt budget: 5,000 callbacks * 10,000 VM ops = 50M ops.
    let ticks = Arc::new(AtomicUsize::new(0));
    conn.progress_handler(
        10_000,
        Some(move || ticks.fetch_add(1, Ordering::Relaxed) >= 5_000),
    )
    .map_err(db_err)?;

    Ok(conn)
}

#[cfg(all(test, feature = "sqlite"))]
mod temp_dir_tests {
    #[test]
    fn private_temp_dirs_are_distinct_and_owner_only() {
        let a = super::create_private_temp_dir("jasper-import-test").unwrap();
        let b = super::create_private_temp_dir("jasper-import-test").unwrap();
        assert_ne!(a, b);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&a).unwrap().permissions().mode();
            assert_eq!(
                mode & 0o077,
                0,
                "temp dir must not be group/world accessible"
            );
        }
        std::fs::remove_dir(&a).unwrap();
        std::fs::remove_dir(&b).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // -- ported from the reference sanitize test suite ----------------------

    #[test]
    fn nothing_usable_falls_back_to_untitled() {
        for name in ["", "   ", "...", ".", "\u{0}\u{1}"] {
            assert_eq!(sanitize_file_name(name, ""), "Untitled", "for {name:?}");
        }
    }

    #[test]
    fn usable_names_are_left_alone() {
        assert_eq!(sanitize_file_name("Meeting notes", ""), "Meeting notes");
        assert_eq!(
            sanitize_file_name("Ünïcödé — em dash", ""),
            "Ünïcödé — em dash"
        );
    }

    #[test]
    fn decomposed_names_are_composed() {
        let composed = "한글 노트";
        assert_eq!(sanitize_file_name(&nfd(composed), ""), composed);
        assert_eq!(sanitize_file_name(&nfd("café"), ""), "café");
    }

    fn nfd(s: &str) -> String {
        // Decompose Hangul algorithmically; Latin cases hand-decomposed.
        let mut out = String::new();
        for c in s.chars() {
            let v = c as u32;
            if (S_BASE..S_BASE + 11172).contains(&v) {
                let off = v - S_BASE;
                out.push(char::from_u32(L_BASE + off / 28 / 21).unwrap());
                out.push(char::from_u32(V_BASE + off / 28 % 21).unwrap());
                if !off.is_multiple_of(28) {
                    out.push(char::from_u32(T_BASE + off % 28).unwrap());
                }
            } else if let Some(pair) = decompose_latin(c) {
                out.push(pair.0);
                out.push(pair.1);
            } else {
                out.push(c);
            }
        }
        out
    }

    fn decompose_latin(c: char) -> Option<(char, char)> {
        let pairs: &[(char, char, char)] = &[
            ('é', 'e', '\u{301}'),
            ('ñ', 'n', '\u{303}'),
            ('ü', 'u', '\u{308}'),
            ('Ü', 'U', '\u{308}'),
            ('ï', 'i', '\u{308}'),
            ('ö', 'o', '\u{308}'),
            ('ô', 'o', '\u{302}'),
            ('ç', 'c', '\u{327}'),
            ('å', 'a', '\u{30A}'),
        ];
        pairs
            .iter()
            .find(|(pre, _, _)| *pre == c)
            .map(|(_, b, m)| (*b, *m))
    }

    #[test]
    fn length_survival_does_not_depend_on_form() {
        let title = "가".repeat(200);
        assert_eq!(
            sanitize_file_name(&nfd(&title), ""),
            sanitize_file_name(&title, "")
        );
    }

    #[test]
    fn separators_cannot_escape() {
        assert_eq!(sanitize_file_name("a/b", ""), "a-b");
        assert_eq!(sanitize_file_name("a\\b", ""), "a-b");
        let traversal = sanitize_file_name("../../etc/passwd", "");
        assert_eq!(traversal, "-..-etc-passwd");
        assert!(!traversal.contains('/') && !traversal.contains('\\'));
    }

    #[test]
    fn filesystem_and_link_characters_go() {
        assert_eq!(sanitize_file_name("a?b<c>d:e*f|g\"h", ""), "abcdefgh");
        assert_eq!(sanitize_file_name("a[b]c#d|e^f", ""), "abcdef");
    }

    #[test]
    fn windows_reserved_names_do_not_survive() {
        assert_eq!(sanitize_file_name("CON", ""), "Untitled");
        assert_eq!(sanitize_file_name("lpt1.txt", ""), "Untitled");
        // Only the whole name is reserved, not a name containing it.
        assert_eq!(sanitize_file_name("CONTENTS", ""), "CONTENTS");
    }

    #[test]
    fn names_cannot_start_with_a_dot_or_end_in_dot_or_space() {
        assert_eq!(sanitize_file_name(".hidden", ""), "hidden");
        assert_eq!(sanitize_file_name("...hidden", ""), "hidden");
        assert_eq!(
            sanitize_file_name(". . . In that Empire", ""),
            "In that Empire"
        );
        assert_eq!(sanitize_file_name("[.]hidden", ""), "hidden");
        assert_eq!(sanitize_file_name("trailing.", ""), "trailing");
        assert_eq!(sanitize_file_name("trailing   ", ""), "trailing");
    }

    const SENTENCE: &str = "In a single-tenant setup, a SaaS application is uniquely deployed to a specific environment not shared with other consumer tenants. This involves having a separate application instance, along with a dedicated database and runtime memory exclusively for each SaaS client.";

    // The byte limit alone: on Windows the path limit cuts sooner, and has
    // its own tests below.
    #[test]
    fn oversized_names_are_cut_down() {
        let name = sanitize_file_name_for(SENTENCE, "", false);
        assert!(name.len() <= 240, "{} chars is still too long", name.len());
        assert!(
            SENTENCE.starts_with(&name),
            "the name should be a prefix of the title"
        );
        assert!(
            !name.ends_with(' '),
            "a trailing space would be refused on Windows"
        );
        assert!(name.ends_with("runtime memory"));
    }

    #[test]
    fn the_limit_is_in_bytes_and_no_character_is_split() {
        for character in ['a', 'é', '漢', '🙂'] {
            let name = sanitize_file_name_for(&character.to_string().repeat(400), "", false);
            let bytes = name.len();
            assert!(bytes <= 240, "{character} gave {bytes} bytes");
            assert!(
                bytes > 236,
                "{character} gave {bytes} bytes, wasting the budget"
            );
            assert!(
                name.chars().all(|c| c == character),
                "{character} came back damaged"
            );
        }
    }

    #[test]
    fn cutting_short_cannot_leave_a_refused_name() {
        assert_eq!(
            sanitize_file_name_for(&format!("CON{}x", " ".repeat(237)), "", true),
            "Untitled"
        );
        assert_eq!(
            sanitize_file_name_for(&format!("Notes.{}", " ".repeat(300)), "", true),
            "Notes"
        );
    }

    #[test]
    fn names_that_already_fit_are_not_touched() {
        let name = "a".repeat(240);
        assert_eq!(sanitize_file_name_for(&name, "", false), name);
    }

    // Regression cases from the reference importer's issue tracker: long
    // machine-generated titles inside deep folders.
    const MINIFIED_CSS: &str = "body{margin:0;padding:0;font-family:-apple-system,BlinkMacSystemFont,\"Segoe UI\",Roboto,sans-serif}.header{color:#333;background:#fff;border-bottom:1px solid #e0e0e0;padding:12px 24px}.header .nav{display:flex;gap:16px}";

    #[test]
    fn on_windows_a_name_is_measured_against_its_folder() {
        let folder = "OneNote/Work notebook/Reference/Snippets";
        let name = sanitize_file_name_for(MINIFIED_CSS, folder, true);
        let full = format!("{folder}/{name}.md");
        assert!(full.len() <= 160, "{full} is {} characters", full.len());
        let stripped: String = MINIFIED_CSS
            .chars()
            .filter(|c| !"?:<>|\"*".contains(*c))
            .collect();
        assert!(
            stripped.starts_with(&name),
            "what is kept is still the start of the title"
        );
    }

    #[test]
    fn deeper_folders_leave_less_of_the_title() {
        let shallow = sanitize_file_name_for(MINIFIED_CSS, "OneNote", true);
        let deep = sanitize_file_name_for(
            MINIFIED_CSS,
            "OneNote/Work notebook/Archive/2019/Reference/Snippets",
            true,
        );
        assert!(
            deep.len() < shallow.len(),
            "{} should be under {}",
            deep.len(),
            shallow.len()
        );
    }

    #[test]
    fn a_folder_with_no_room_still_leaves_a_readable_name() {
        let name = sanitize_file_name_for(MINIFIED_CSS, &format!("{}a", "a/".repeat(90)), true);
        assert_eq!(
            name.len(),
            24,
            "the path is lost either way; the name need not be"
        );
    }

    #[test]
    fn elsewhere_the_folder_costs_nothing() {
        let deep = sanitize_file_name_for(
            MINIFIED_CSS,
            "OneNote/Work notebook/Archive/2019/Reference/Snippets",
            false,
        );
        assert_eq!(deep, sanitize_file_name_for(MINIFIED_CSS, "", false));
        assert!(deep.len() > 200, "this one is inside the byte limit anyway");
    }

    #[test]
    fn path_segments_are_measured_against_the_ones_before_on_windows() {
        let path = sanitize_file_path_for(&format!("Work notebook/{MINIFIED_CSS}"), "", true);
        let mut parts = path.split('/');
        let notebook = parts.next().unwrap();
        let snippet = parts.next().unwrap();
        assert!(
            path.len() <= 152,
            "{} characters leaves nothing for a name",
            path.len()
        );
        assert_eq!(
            notebook, "Work notebook",
            "a folder that fits is left as it is"
        );
        assert!(
            snippet.len() < 140,
            "the one that does not is cut, and {} is not",
            snippet.len()
        );
    }

    #[test]
    fn a_path_with_no_fitting_arrangement_still_names_its_levels() {
        let path = sanitize_file_path_for(
            &format!("{MINIFIED_CSS}/{MINIFIED_CSS}/{MINIFIED_CSS}"),
            "",
            true,
        );
        let segments: Vec<&str> = path.split('/').collect();
        assert_eq!(
            segments.len(),
            3,
            "every level the source named is still a level"
        );
        assert!(
            segments.iter().all(|s| s.len() >= 24),
            "and none of them is a stub"
        );
        assert!(path.len() < MINIFIED_CSS.len(), "what can be given back is");
    }

    #[test]
    fn the_parent_folder_is_spent_from_the_budget_but_not_returned() {
        let alone = sanitize_file_path_for(MINIFIED_CSS, "", true);
        let under = sanitize_file_path_for(MINIFIED_CSS, "Evernote/Imported/Work notebook", true);
        assert!(
            under.len() < alone.len(),
            "{} should leave less than {}",
            under.len(),
            alone.len()
        );
        assert_eq!(
            sanitize_file_path("Inbox", "Evernote/A folder named after a note."),
            "Inbox"
        );
    }

    #[test]
    fn control_characters_go_astral_stay() {
        assert_eq!(strip_control_characters("a\u{0}b\u{1f}c"), "abc");
        assert_eq!(strip_control_characters("a\u{85}b"), "ab");
        assert_eq!(strip_control_characters("a\u{1F642}b"), "a\u{1F642}b");
        assert_eq!(sanitize_file_name("note\u{0}name", ""), "notename");
    }

    #[test]
    fn every_path_segment_goes_through_the_same_rule() {
        assert_eq!(sanitize_file_path("Work/Q1 Plan", ""), "Work/Q1 Plan");
        assert_eq!(sanitize_file_path("a/b/c", ""), "a/b/c");
        assert_eq!(sanitize_file_path("a\\b", ""), "a-b");
    }

    #[test]
    fn refused_segments_are_fixed_where_they_stand() {
        assert_eq!(sanitize_file_path("Reports./Q1", ""), "Reports/Q1");
        assert_eq!(sanitize_file_path("Work/  Draft  ", ""), "Work/Draft");
        assert_eq!(
            sanitize_file_path("Work/con/notes", ""),
            "Work/Untitled/notes"
        );
    }

    #[test]
    fn empty_segments_contribute_nothing() {
        assert_eq!(sanitize_file_path("Work//Q1", ""), "Work/Q1");
        assert_eq!(sanitize_file_path("/Work/", ""), "Work");
        assert_eq!(sanitize_file_path("   ", ""), "");
    }

    #[test]
    fn unusable_segments_still_become_folders() {
        assert_eq!(sanitize_file_path("Work/.../Q1", ""), "Work/Untitled/Q1");
    }

    // -- crate-local helpers ------------------------------------------------

    #[test]
    fn available_names_append_suffixes_before_the_extension() {
        let taken = ["N.md", "N 1.md"];
        let is_taken = |c: &str| taken.contains(&c);
        assert_eq!(available_file_name("N.md", is_taken), "N 2.md");
        assert_eq!(available_file_name("N.md", |_| false), "N.md");
        let taken = ["folder"];
        assert_eq!(
            available_file_name("folder", |c| taken.contains(&c)),
            "folder 1"
        );
        // A leading dot is not an extension (the whole name is the stem).
        let taken = ["folder", ".md"];
        assert_eq!(available_file_name(".md", |c| taken.contains(&c)), ".md 1");
    }

    #[test]
    fn frontmatter_roundtrip() {
        let mut map = serde_json::Map::new();
        map.insert("title".into(), json!("Hi"));
        map.insert("n".into(), json!(3));
        let block = serialize_front_matter(&map);
        assert!(block.starts_with("---\n"));
        let (parsed, body) = parse_front_matter_block(&format!("{block}body here")).unwrap();
        assert_eq!(parsed["title"], "Hi");
        assert_eq!(parsed["n"], 3);
        assert_eq!(body, "body here");
    }

    #[test]
    fn empty_frontmatter_serializes_to_nothing() {
        assert_eq!(serialize_front_matter(&serde_json::Map::new()), "");
        assert_eq!(parse_front_matter_block("---\n---\nbody"), None);
        assert_eq!(parse_front_matter_block("no frontmatter"), None);
        assert_eq!(parse_front_matter_block("---\n[1, 2]\n---\nbody"), None);
    }

    #[test]
    fn crlf_frontmatter_parses() {
        let (map, body) =
            parse_front_matter_block("---\r\ntitle: A\r\n---\r\nbody").expect("crlf block");
        assert_eq!(map["title"], "A");
        assert_eq!(body, "body");
    }

    #[test]
    fn uid_is_stable() {
        assert_eq!(gen_uid("abc", 1), gen_uid("abc", 1));
        assert_ne!(gen_uid("abc", 1), gen_uid("abc", 2));
        let id = gen_uid_random(12);
        assert_eq!(id.len(), 12);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(gen_uid_random(12), gen_uid_random(12));
    }

    #[test]
    fn strips_heading() {
        let (h, b) = strip_leading_heading("# Title\nbody").unwrap();
        assert_eq!(h, "Title");
        assert_eq!(b, "body");
        assert_eq!(strip_leading_heading("plain"), None);
        assert_eq!(first_nonempty_line("\n  hi \n"), Some("hi"));
    }

    #[test]
    fn tags_are_cleaned() {
        // Slashes survive (any script, path-like tags kept); punctuation that
        // would break tag parsing goes, and one leading '#' is stripped.
        assert_eq!(sanitize_tag("#my/tag", ""), "my/tag");
        assert_eq!(sanitize_tag("#Hello", ""), "Hello");
        // Spaces are not in the illegal set; '#' is.
        assert_eq!(sanitize_tag("a b", "-"), "a b");
        assert_eq!(sanitize_tag("a#b", "-"), "a-b");
        assert_eq!(sanitize_tag("proj.ekt", ""), "projekt");
    }

    #[test]
    fn misc_ports() {
        assert_eq!(plural(1, "note"), "1 note");
        assert_eq!(plural(3, "note"), "3 notes");
        assert_eq!(extension_from_name("photo.jpeg"), Some("jpeg"));
        assert_eq!(extension_from_name("noext"), None);
        assert_eq!(extension_from_name("archive.tar.gz"), Some("gz"));
        // The reference only checks the extension run itself, not the stem.
        assert_eq!(extension_from_name("weird .md"), Some("md"));
        assert_eq!(extension_from_name("trailing."), None);
        assert_eq!(extension_from_bytes(&[0x89, b'P', b'N', b'G']), Some("png"));
        assert_eq!(extension_from_bytes(b"%PDF-1.7 rest"), Some("pdf"));
        assert_eq!(extension_from_bytes(b"RIFFxxxxWEBP"), Some("webp"));
        assert_eq!(extension_from_bytes(b"nope"), None);
    }
}

#[cfg(test)]
#[path = "util_hostile_tests.rs"]
mod hostile_tests;
