//! Roam page-title helpers: name sanitization that keeps `/` (a namespaced
//! page title becomes a folder), and daily-note-page (DNP) title conversion
//! (port of the reference `roam/utils.ts`).
//!
//! Roam titles its daily notes `February 15th, 2024`. The destination
//! vault's users write theirs `YYYY-MM-DD` (or whatever their daily-note
//! format is), so a title — and every `[[wikilink]]` naming it — runs
//! through [`convert_date_string`]. Anything that is not a canonical
//! `MMMM Do, YYYY` title passes through untouched.

use crate::util::strip_control_characters;

/// Full English month names, as a date formatter spells them.
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Abbreviated month names, as a date formatter spells them.
const MONTHS_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Weekday names, Sunday-first (the convention the reference formatter uses).
const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// Weekday abbreviations, Sunday-first.
const WEEKDAYS_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// Windows reserved device names, `^(con|prn|aux|nul|com[0-9]|lpt[0-9])(\..*)?$`.
fn is_windows_reserved(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    if bytes.len() < 3 {
        return false;
    }
    // A title opening with a multi-byte character (`😀`, `日本`) has no
    // char boundary at byte 3; slicing it panicked the whole import.
    let Some(stem) = lower.get(..3) else {
        return false;
    };
    let digit_tail =
        matches!(stem, "com" | "lpt") && bytes.get(3).is_some_and(|b| b.is_ascii_digit());
    if !matches!(stem, "con" | "prn" | "aux" | "nul") && !digit_tail {
        return false;
    }
    let consumed = if digit_tail { 4 } else { 3 };
    // `(\..*)?` after the reserved stem: nothing, or a dot-led remainder.
    let rest = &lower[consumed..];
    rest.is_empty() || rest.starts_with('.')
}

/// Sanitize a page title into a note name, keeping `/` so a namespaced
/// title (`roam/css`) still becomes a folder. Mirrors the reference
/// sanitization order exactly: a title that is only dots vanishes, then
/// trailing dots and spaces, then a whole-name Windows reserved word (which
/// vanishes rather than falling back), then square brackets, then one
/// leading dot.
pub(crate) fn sanitize_file_name_keep_path(name: &str) -> String {
    // `/?<>\\:*|"` go first; a path separator stays.
    let cleaned: String = name
        .chars()
        .filter(|c| !matches!(c, '?' | '<' | '>' | '\\' | ':' | '*' | '|' | '"'))
        .collect();
    let cleaned = strip_control_characters(&cleaned);
    // `^\.+$` — a name that is entirely dots is dropped.
    if !cleaned.is_empty() && cleaned.chars().all(|c| c == '.') {
        return String::new();
    }
    // `[. ]+$` — trailing dots and spaces.
    let trimmed = cleaned.trim_end_matches(['.', ' ']);
    if is_windows_reserved(trimmed) {
        return String::new();
    }
    let no_brackets: String = trimmed.chars().filter(|c| *c != '[' && *c != ']').collect();
    // `^\.` — one leading dot.
    no_brackets
        .strip_prefix('.')
        .unwrap_or(&no_brackets)
        .to_string()
}

/// The ordinal suffix a date formatter writes for a day number.
fn ordinal_suffix(day: u32) -> &'static str {
    match day % 100 {
        11..=13 => "th",
        _ => match day % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        },
    }
}

/// Days from 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp as i64 + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// A parsed calendar date (no time-of-day; daily notes are whole days).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CalendarDate {
    year: i64,
    month: u32,
    day: u32,
}

impl CalendarDate {
    /// Format with the reference `MMMM Do, YYYY` shape, e.g.
    /// `February 15th, 2024`. Used for the round-trip check.
    fn format_mmmm_do_yyyy(&self) -> String {
        format!(
            "{} {}{}, {}",
            MONTHS[(self.month - 1) as usize],
            self.day,
            ordinal_suffix(self.day),
            self.year
        )
    }
}

/// Parse a canonical `MMMM Do, YYYY` title into a date. The round-trip
/// check in [`convert_date_string`] makes leniency harmless: anything the
/// formatter would not spell back the same way is rejected there, so this
/// only needs to accept the canonical spelling (exact-case month name,
/// digits, the correct ordinal, `, ` before the year).
fn parse_mmmm_do_yyyy(s: &str) -> Option<CalendarDate> {
    let (name, rest) = s.split_once(' ')?;
    let month = MONTHS.iter().position(|m| *m == name)? as u32 + 1;
    // Day digits, then the ordinal, then ", ", then the four-digit year.
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 2 {
        return None;
    }
    let day: u32 = digits.parse().ok()?;
    let rest = &rest[digits.len()..];
    let suffix = ordinal_suffix(day);
    let rest = rest.strip_prefix(suffix)?;
    let rest = rest.strip_prefix(", ")?;
    if rest.len() != 4 || !rest.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let year: i64 = rest.parse().ok()?;
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    Some(CalendarDate { year, month, day })
}

/// Render a date with a formatter-token string. Supported tokens: `YYYY`,
/// `YY`, `MMMM`, `MMM`, `MM`, `M`, `DD`, `Do`, `D`, `dddd`, `ddd`, `dd`,
/// `d`, `HH`, `H`, `hh`, `h`, `mm`, `m`, `ss`, `s`, `A`, `a`, and
/// bracketed literal text. An unsupported token passes through as its own
/// letters.
fn format_date(date: CalendarDate, format: &str) -> String {
    let mut out = String::with_capacity(format.len() + 8);
    let chars: Vec<char> = format.chars().collect();
    let mut at = 0usize;
    while at < chars.len() {
        if chars[at] == '[' {
            // Bracketed literal text.
            at += 1;
            while at < chars.len() && chars[at] != ']' {
                out.push(chars[at]);
                at += 1;
            }
            at += 1; // closing bracket
            continue;
        }
        let rest: String = chars[at..].iter().collect();
        let weekday =
            ((days_from_civil(date.year, date.month, date.day) + 4).rem_euclid(7)) as usize;
        let token: [(&str, String); 23] = [
            ("YYYY", date.year.to_string()),
            ("YY", format!("{:02}", date.year.rem_euclid(100))),
            ("MMMM", MONTHS[(date.month - 1) as usize].to_string()),
            ("MMM", MONTHS_SHORT[(date.month - 1) as usize].to_string()),
            ("MM", format!("{:02}", date.month)),
            ("Do", format!("{}{}", date.day, ordinal_suffix(date.day))),
            ("DD", format!("{:02}", date.day)),
            ("dddd", WEEKDAYS[weekday].to_string()),
            ("ddd", WEEKDAYS_SHORT[weekday].to_string()),
            ("dd", WEEKDAYS_SHORT[weekday][..2].to_string()),
            ("M", date.month.to_string()),
            ("D", date.day.to_string()),
            ("d", weekday.to_string()),
            ("HH", "00".to_string()),
            ("H", "0".to_string()),
            ("hh", "12".to_string()),
            ("h", "12".to_string()),
            ("mm", "00".to_string()),
            ("m", "0".to_string()),
            ("ss", "00".to_string()),
            ("s", "0".to_string()),
            ("A", "AM".to_string()),
            ("a", "am".to_string()),
        ];
        match token.iter().find(|(t, _)| rest.starts_with(t)) {
            Some((t, value)) => {
                out.push_str(value);
                at += t.len();
            }
            None => {
                out.push(chars[at]);
                at += 1;
            }
        }
    }
    out
}

/// Convert a Roam daily-note title into the user's daily-note format
/// (port of `convertDateString`). Titles that are not canonical
/// `MMMM Do, YYYY` dates are returned unchanged.
pub(crate) fn convert_date_string(date_string: &str, new_format: &str) -> String {
    let Some(date) = parse_mmmm_do_yyyy(date_string) else {
        return date_string.to_string();
    };
    // Round-trip guard, as the reference does: the formatter must spell the
    // input back exactly, or the input was not a daily-note title.
    if date.format_mmmm_do_yyyy() != date_string {
        return date_string.to_string();
    }
    format_date(date, new_format)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multibyte_titles_do_not_panic_the_reserved_name_check() {
        assert_eq!(sanitize_file_name_keep_path("😀"), "😀");
        assert_eq!(sanitize_file_name_keep_path("日本語"), "日本語");
        assert!(!is_windows_reserved("a😀"));
        assert!(is_windows_reserved("CON.txt"));
    }

    #[test]
    fn converts_canonical_daily_note_titles() {
        assert_eq!(
            convert_date_string("February 15th, 2024", "YYYY-MM-DD"),
            "2024-02-15"
        );
        assert_eq!(
            convert_date_string("January 1st, 2021", "YYYY-MM-DD"),
            "2021-01-01"
        );
        assert_eq!(
            convert_date_string("March 3rd, 1999", "YYYY-MM-DD"),
            "1999-03-03"
        );
        assert_eq!(
            convert_date_string("May 22nd, 2020", "YYYY-MM-DD"),
            "2020-05-22"
        );
        assert_eq!(
            convert_date_string("November 30th, 2021", "YYYY-MM-DD"),
            "2021-11-30"
        );
        // Leap day.
        assert_eq!(
            convert_date_string("February 29th, 2020", "YYYY-MM-DD"),
            "2020-02-29"
        );
    }

    #[test]
    fn rejects_non_canonical_titles() {
        // Wrong ordinal for the day.
        assert_eq!(
            convert_date_string("February 15st, 2024", "YYYY-MM-DD"),
            "February 15st, 2024"
        );
        // Lower-case month (the formatter spells it capitalized).
        assert_eq!(
            convert_date_string("february 15th, 2024", "YYYY-MM-DD"),
            "february 15th, 2024"
        );
        // Not a date at all.
        assert_eq!(convert_date_string("Sapiens", "YYYY-MM-DD"), "Sapiens");
        assert_eq!(convert_date_string("", "YYYY-MM-DD"), "");
        // Impossible dates.
        assert_eq!(
            convert_date_string("February 30th, 2021", "YYYY-MM-DD"),
            "February 30th, 2021"
        );
        assert_eq!(
            convert_date_string("February 29th, 2021", "YYYY-MM-DD"),
            "February 29th, 2021"
        );
        // Short year.
        assert_eq!(
            convert_date_string("February 15th, 24", "YYYY-MM-DD"),
            "February 15th, 24"
        );
    }

    #[test]
    fn formats_other_daily_note_shapes() {
        assert_eq!(
            convert_date_string("February 15th, 2024", "dddd, MMMM Do YYYY"),
            "Thursday, February 15th 2024"
        );
        assert_eq!(
            convert_date_string("February 15th, 2024", "MM/DD/YYYY"),
            "02/15/2024"
        );
        assert_eq!(
            convert_date_string("February 15th, 2024", "[DNP ]YYYY[-]MM[-]DD"),
            "DNP 2024-02-15"
        );
    }

    #[test]
    fn keeps_path_separators_and_drops_hostile_characters() {
        assert_eq!(sanitize_file_name_keep_path("roam/css"), "roam/css");
        assert_eq!(sanitize_file_name_keep_path("A[B]"), "AB");
        assert_eq!(sanitize_file_name_keep_path("C# Notes"), "C# Notes");
        assert_eq!(sanitize_file_name_keep_path("a?b<c>d:e*f|g\"h"), "abcdefgh");
        assert_eq!(sanitize_file_name_keep_path("back\\slash"), "backslash");
        assert_eq!(sanitize_file_name_keep_path(".hidden"), "hidden");
        assert_eq!(sanitize_file_name_keep_path("..two"), ".two");
        assert_eq!(sanitize_file_name_keep_path("trailing."), "trailing");
        assert_eq!(sanitize_file_name_keep_path("trailing  "), "trailing");
        assert_eq!(sanitize_file_name_keep_path("..."), "");
        assert_eq!(sanitize_file_name_keep_path("CON"), "");
        assert_eq!(sanitize_file_name_keep_path("lpt1.txt"), "");
        assert_eq!(sanitize_file_name_keep_path("CONtent"), "CONtent");
        assert_eq!(sanitize_file_name_keep_path("a\u{0}b"), "ab");
        assert_eq!(sanitize_file_name_keep_path(""), "");
    }
}
