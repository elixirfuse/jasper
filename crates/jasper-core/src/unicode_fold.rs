//! Dependency-free accent folding and NFC composition.
//!
//! The `DECOMP` table is generated from Unicode data, avoiding a normalization
//! crate. Used for accent-insensitive search/switcher matching and for composing
//! NFD filenames (macOS, zip archives) to NFC: Latin, Greek, Cyrillic, kana and
//! Hangul.

#[path = "unicode_fold_data.rs"]
mod data;

use data::{DECOMP, MARK_CLASSES};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

fn is_combining(c: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&c)
}

/// The kana voicing marks: `が` is not a `か` with an accent, so they are composed
/// but never stripped.
fn is_voicing(c: char) -> bool {
    matches!(c, '\u{3099}' | '\u{309a}')
}

/// Conjoining Hangul vowels and final consonants.
fn is_jamo_tail(c: char) -> bool {
    ('\u{1161}'..='\u{1175}').contains(&c) || ('\u{11a8}'..='\u{11c2}').contains(&c)
}

/// `c` without any of its marks. The table holds one level per entry, so a
/// letter with two marks (`ệ` -> `ẹ` -> `e`) takes two steps.
fn plain_base(mut c: char) -> char {
    while (c as u32) >= 0xC0 {
        match DECOMP.binary_search_by_key(&c, |e| e.0) {
            Ok(i) if !is_voicing(DECOMP[i].2) => c = DECOMP[i].1,
            _ => break,
        }
    }
    c
}

/// Lowercase and without marks, for comparing names one character at a time.
pub(crate) fn plain_lower(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    plain_base(c.to_lowercase().next().unwrap_or(c))
}

/// `s` with its kana and Hangul composed. Folding drops the other marks, these
/// it has to keep, so both spellings must look the same first.
fn composed(s: &str) -> Cow<'_, str> {
    if s.chars().any(|c| is_voicing(c) || is_jamo_tail(c)) {
        Cow::Owned(to_nfc(s))
    } else {
        Cow::Borrowed(s)
    }
}

fn translit(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        'ø' => "o",
        'đ' | 'ð' => "d",
        'ħ' => "h",
        'ı' => "i",
        'þ' => "th",
        'ł' => "l",
        // Greek final sigma: `Σ`/`σ`/`ς` all compare equal. Mirrors
        // src/js/core/text_fold.js's _FOLD_TRANSLIT (keep both in sync).
        'ς' => "σ",
        _ => return None,
    })
}

/// Case-fold, strip diacritics and transliterate (`Łódź` -> `lodz`,
/// `Straße` -> `strasse`, `café` -> `cafe`). Output is for comparison only.
pub fn fold(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(s.len());
    for c in composed(s).chars() {
        // `İ` lowercases to an `i` and a mark, so the marks go after that step.
        for lc in c.to_lowercase().filter(|&c| !is_combining(c)) {
            let base = plain_base(lc);
            match translit(base) {
                Some(t) => out.push_str(t),
                None => out.push(base),
            }
        }
    }
    out
}

/// Strip diacritics and transliterate but KEEP case (`Café` -> `Cafe`,
/// `STRAẞE` -> `STRASSE`). For case-sensitive operators (Bases filters) that
/// should become accent-insensitive without also becoming case-blind. ASCII
/// input is returned unchanged, so numeric/date/boolean literals compare
/// exactly as before.
pub fn fold_marks(s: &str) -> String {
    if s.is_ascii() {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    for c in composed(s).chars() {
        if is_combining(c) {
            continue;
        }
        let base = plain_base(c);
        let mut lower = base.to_lowercase();
        let single_lower = match (lower.next(), lower.next()) {
            (Some(l), None) => Some(l),
            _ => None,
        };
        match single_lower.and_then(translit) {
            Some(t) if base.is_uppercase() => out.push_str(&t.to_uppercase()),
            Some(t) => out.push_str(t),
            None => out.push(base),
        }
    }
    out
}

fn mark_class(c: char) -> u8 {
    if is_voicing(c) {
        return 8;
    }
    if !is_combining(c) {
        return 0;
    }
    let run = MARK_CLASSES.partition_point(|&(last, _)| last < c);
    MARK_CLASSES[run].1
}

/// The one character for `a` followed by `b`, if there is one.
fn compose(a: char, b: char) -> Option<char> {
    static PAIRS: LazyLock<HashMap<(char, char), char>> =
        LazyLock::new(|| DECOMP.iter().map(|&(c, a, b)| ((a, b), c)).collect());
    if !is_jamo_tail(b) {
        return PAIRS.get(&(a, b)).copied();
    }
    // A syllable is arithmetic: 19 leads x 21 vowels x 28 finals, in that order.
    let (a, b) = (a as u32, b as u32);
    let syllable = match (a, b) {
        (0x1100..=0x1112, 0x1161..=0x1175) => 0xAC00 + ((a - 0x1100) * 21 + b - 0x1161) * 28,
        (0xAC00..=0xD7A3, 0x11A8..) if (a - 0xAC00) % 28 == 0 => a + b - 0x11A7,
        _ => return None,
    };
    char::from_u32(syllable)
}

/// Compose base + combining-mark pairs into precomposed characters: NFC for
/// Latin, Greek, Cyrillic, kana and Hangul. A string without any is returned
/// as it is.
pub fn to_nfc(s: &str) -> String {
    let combines = |c: char| is_combining(c) || is_voicing(c) || is_jamo_tail(c);
    if !s.chars().any(combines) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut starter: Option<char> = None;
    let mut marks: Vec<(u8, char)> = Vec::new();
    for c in s.chars() {
        let class = mark_class(c);
        if class != 0 {
            marks.push((class, c));
            continue;
        }
        if let (Some(last), true) = (starter, marks.is_empty()) {
            starter = compose(last, c);
            if starter.is_some() {
                continue;
            }
            out.push(last);
        } else {
            flush(&mut out, starter, &mut marks);
        }
        starter = Some(c);
    }
    flush(&mut out, starter, &mut marks);
    out
}

/// Write `starter` and its marks, composed. The marks go in canonical order
/// first: `e` + circumflex + dot below is the same letter as with the dot first.
fn flush(out: &mut String, starter: Option<char>, marks: &mut Vec<(u8, char)>) {
    let mut base = starter;
    // The letter's own marks take part in that order too: `ḃ` + dot below is
    // `ḅ` + dot above.
    while let Some(i) = base
        .filter(|_| !marks.is_empty())
        .and_then(|b| DECOMP.binary_search_by_key(&b, |e| e.0).ok())
    {
        let (_, letter, mark) = DECOMP[i];
        base = Some(letter);
        marks.insert(0, (mark_class(mark), mark));
    }
    marks.sort_by_key(|&(class, _)| class);
    let mut blocked = 0;
    marks.retain(|&(class, mark)| {
        let whole = base.filter(|_| class > blocked);
        if let Some(whole) = whole.and_then(|b| compose(b, mark)) {
            base = Some(whole);
            return false;
        }
        blocked = class;
        true
    });
    out.extend(base);
    out.extend(marks.drain(..).map(|(_, mark)| mark));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_accents_and_transliterates() {
        assert_eq!(fold("Café"), "cafe");
        assert_eq!(fold("Łódź"), "lodz");
        assert_eq!(fold("Straße"), "strasse");
        assert_eq!(fold("Ærø đ ð ħ ı œ þ"), "aero d d h i oe th");
        assert_eq!(fold("cafe\u{301}"), "cafe");
    }

    #[test]
    fn letters_with_two_marks_fold_and_compose() {
        assert_eq!(fold("Phở Việt Nam tiệm"), "pho viet nam tiem");
        assert_eq!(fold("ǖ Ǻ ṩ"), "u a s");
        assert_eq!(fold_marks("Phở Việt Ấ"), "Pho Viet A");
        assert_eq!(to_nfc("e\u{323}\u{302}"), "ệ");
        assert_eq!(to_nfc("Vie\u{323}\u{302}t"), "Việt");
    }

    #[test]
    fn decomposition_table_is_sorted_for_the_binary_search() {
        assert!(DECOMP.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn folds_greek_final_sigma() {
        assert_eq!(fold("ΟΔΟΣ"), "οδοσ");
        assert_eq!(fold("οδος"), "οδοσ");
    }

    #[test]
    fn fold_marks_keeps_case() {
        assert_eq!(fold_marks("Café"), "Cafe");
        assert_eq!(fold_marks("Straße ẞ Æ Ø Ł Þ"), "Strasse SS AE O L TH");
        assert_eq!(fold_marks("cafe\u{301}"), "cafe");
        assert_eq!(fold_marks("2024-01-01"), "2024-01-01");
    }

    #[test]
    fn composes_nfd_to_nfc() {
        assert_eq!(to_nfc("cafe\u{301}"), "caf\u{e9}");
        assert_eq!(to_nfc("plain"), "plain");
        // Marks in another order, a mark nothing takes, marks without a letter.
        assert_eq!(to_nfc("e\u{302}\u{323}"), "ệ");
        assert_eq!(to_nfc("x\u{301}y\u{301}"), "x\u{301}ý");
        assert_eq!(to_nfc("\u{301}a"), "\u{301}a");
        assert_eq!(to_nfc("\u{438}\u{306} \u{3b1}\u{301}"), "й ά");
        assert_eq!(to_nfc("か\u{3099}ハ\u{309a}"), "がパ");
        let hangul = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af} \u{1100}\u{1161}";
        assert_eq!(to_nfc(hangul), "한글 가");
    }

    #[test]
    fn both_spellings_of_a_word_fold_the_same() {
        let pairs = [
            ("Йод", "и\u{306}од"),
            ("がパ", "か\u{3099}ハ\u{309a}"),
            ("한글", "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}"),
            ("Ά", "α\u{301}"),
            ("İ", "i"),
        ];
        for (a, b) in pairs {
            assert_eq!(fold(a), fold(b), "{a}");
            assert_eq!(fold_marks(&a.to_lowercase()), fold_marks(b), "{a}");
        }
        // Another letter, not the same one with an accent.
        assert_ne!(fold("が"), fold("か"));
    }
}
