//! Dependency-free Latin accent folding and NFC composition.
//!
//! The `DECOMP` table is generated from Unicode NFD data (Latin-1, Latin
//! Extended-A/B, Latin Extended Additional), avoiding a normalization crate.
//! Used for accent-insensitive search/switcher matching and for composing
//! macOS NFD filenames to NFC.

#[path = "unicode_fold_data.rs"]
mod data;

use data::DECOMP;

fn is_combining(c: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&c)
}

/// `c` without any of its marks. The table holds one level per entry, so a
/// letter with two marks (`ệ` -> `ẹ` -> `e`) takes two steps.
fn plain_base(mut c: char) -> char {
    while (c as u32) >= 0xC0 {
        match DECOMP.binary_search_by_key(&c, |e| e.0) {
            Ok(i) => c = DECOMP[i].1,
            Err(_) => break,
        }
    }
    c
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
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if is_combining(c) {
            continue;
        }
        for lc in c.to_lowercase() {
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
    for c in s.chars() {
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

/// Compose base + combining-mark pairs into precomposed characters (NFC for
/// the Latin range). Strings with no combining marks are returned as-is.
pub fn to_nfc(s: &str) -> String {
    if !s.chars().any(is_combining) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if is_combining(c) {
            if let Some(prev) = out.chars().last() {
                if let Some(e) = DECOMP.iter().find(|e| e.1 == prev && e.2 == c) {
                    out.pop();
                    out.push(e.0);
                    continue;
                }
            }
        }
        out.push(c);
    }
    out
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
    }
}
