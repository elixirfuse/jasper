//! Notion date reading (port of `date-values.ts`).
//!
//! Notion displays dates in the workspace locale; the HTML export carries
//! both the display text and (usually) a machine-readable `datetime`
//! attribute. This module reads both: named dates ("March 1, 2024",
//! "11 janvier 2026", "2026年10月12日"), numeric day/month orders inferred
//! from the export as a whole, AM/PM times, `→` ranges, and `(GMT+2)` /
//! `(PDT)` zone suffixes. Wall-clock times are kept as the export wrote
//! them; instants are derived only for file timestamps.
//!
//! Deliberate difference from the reference: its month-name table is
//! built at runtime through `Intl.DateTimeFormat`; here the same 15
//! locales' month names are a static table, and a date written without a
//! year defaults to the current year when no archive year is known. A
//! wall-clock time without zone information is held as-if UTC (the
//! reference holds the importing machine's local zone), which only shifts
//! restored file timestamps, never written property values.

use crate::formats::notion::dom as dom_help;
use markup5ever_rcdom::Handle;
use std::cell::RefCell;
use std::collections::HashSet;

/// Day-first / month-first evidence, per the reference's `NotionDateOrder`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DateOrder {
    DayFirst,
    MonthFirst,
}

/// One `<time>` reading: display text, optional machine-readable value,
/// and a fixed UTC offset when the text names one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NotionDateValue {
    pub text: String,
    pub datetime: Option<String>,
    /// Minutes east of UTC, when the displayed time names a fixed offset.
    pub offset: Option<i64>,
}

/// A read wall-clock: its parts plus whether the source named a zone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WallClock {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// Seconds east of UTC encoded in the source value, when zoned.
    pub offset_secs: i64,
    pub zoned: bool,
}

impl WallClock {
    /// The wall-clock formatted the way the reference's `parseDate` does:
    /// date-only at midnight, else `YYYY-MM-DDTHH:mm`.
    pub fn format(&self) -> String {
        crate::formats::notion::utils::parse_date(
            self.year,
            self.month,
            self.day,
            self.hour,
            self.minute,
        )
    }

    /// Naive milliseconds treating the wall clock as UTC.
    pub fn naive_ms(&self) -> i64 {
        let days = days_from_civil(self.year, self.month, self.day);
        (days * 86_400 + self.hour as i64 * 3600 + self.minute as i64 * 60 + self.second as i64)
            * 1000
    }
}

/// Howard Hinnant's `days_from_civil`.
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64) + 9;
    let mp = if mp >= 12 { mp - 12 } else { mp };
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Civil year for a count of days since 1970-01-01.
fn civil_year(days: i64) -> i32 {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let yoe = z - era * 146_097;
    (yoe / 365 - yoe / 1460 - yoe / 146_096 + era * 400) as i32
}

fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn valid_date(year: i32, month: u32, day: u32) -> bool {
    (1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month)
}

// ---------------------------------------------------------------------------
// Month-name table (the reference builds this through Intl at first use).
// ---------------------------------------------------------------------------

const DAY_FIRST: u8 = 1;
const MONTH_FIRST: u8 = 2;
const BOTH_ORDERS: u8 = DAY_FIRST | MONTH_FIRST;

/// `(name, month 1-12, orders)`. Names are lowercased and dot-stripped
/// (the reference's `monthKey`). English names carry both orders (en-US
/// writes month-first, en-GB day-first); every other locale in the
/// reference's language list writes day-first. Names marked `B` below are
/// the `sept`-style overlaps between languages.
#[rustfmt::skip]
const MONTH_NAMES: &[(&str, u32, u8)] = &[
    // en-US + en-GB (both orders)
    ("january", 1, BOTH_ORDERS), ("jan", 1, BOTH_ORDERS),
    ("february", 2, BOTH_ORDERS), ("feb", 2, BOTH_ORDERS),
    ("march", 3, BOTH_ORDERS), ("mar", 3, BOTH_ORDERS),
    ("april", 4, BOTH_ORDERS), ("apr", 4, BOTH_ORDERS),
    ("may", 5, BOTH_ORDERS),
    ("june", 6, BOTH_ORDERS), ("jun", 6, BOTH_ORDERS),
    ("july", 7, BOTH_ORDERS), ("jul", 7, BOTH_ORDERS),
    ("august", 8, BOTH_ORDERS), ("aug", 8, BOTH_ORDERS),
    ("september", 9, BOTH_ORDERS), ("sep", 9, BOTH_ORDERS), ("sept", 9, BOTH_ORDERS),
    ("october", 10, BOTH_ORDERS), ("oct", 10, BOTH_ORDERS),
    ("november", 11, BOTH_ORDERS), ("nov", 11, BOTH_ORDERS),
    ("december", 12, BOTH_ORDERS), ("dec", 12, BOTH_ORDERS),
    // fr (day-first; shared names already cover mars/mai/aout-adjacent forms)
    ("janvier", 1, DAY_FIRST), ("janv", 1, DAY_FIRST),
    ("février", 2, DAY_FIRST), ("févr", 2, DAY_FIRST),
    ("mars", 3, DAY_FIRST),
    ("avril", 4, DAY_FIRST), ("avr", 4, DAY_FIRST),
    ("mai", 5, DAY_FIRST),
    ("juin", 6, DAY_FIRST),
    ("juillet", 7, DAY_FIRST), ("juil", 7, DAY_FIRST),
    ("août", 8, DAY_FIRST),
    ("septembre", 9, DAY_FIRST),
    ("octobre", 10, DAY_FIRST),
    ("novembre", 11, DAY_FIRST),
    ("décembre", 12, DAY_FIRST), ("déc", 12, DAY_FIRST),
    // de (juni/juli also nl, da, nb and sv; mai also nb and pt)
    ("januar", 1, DAY_FIRST),
    ("februar", 2, DAY_FIRST),
    ("märz", 3, DAY_FIRST), ("mär", 3, DAY_FIRST),
    ("juni", 6, DAY_FIRST),
    ("juli", 7, DAY_FIRST),
    ("oktober", 10, DAY_FIRST), ("okt", 10, DAY_FIRST),
    ("dezember", 12, DAY_FIRST), ("dez", 12, DAY_FIRST),
    // es
    ("enero", 1, DAY_FIRST), ("ene", 1, DAY_FIRST),
    ("febrero", 2, DAY_FIRST),
    ("marzo", 3, DAY_FIRST),
    ("abril", 4, DAY_FIRST), ("abr", 4, DAY_FIRST),
    ("mayo", 5, DAY_FIRST),
    ("junio", 6, DAY_FIRST),
    ("julio", 7, DAY_FIRST),
    ("agosto", 8, DAY_FIRST), ("ago", 8, DAY_FIRST),
    ("septiembre", 9, DAY_FIRST),
    ("octubre", 10, DAY_FIRST),
    ("noviembre", 11, DAY_FIRST),
    ("diciembre", 12, DAY_FIRST), ("dic", 12, DAY_FIRST),
    // pt
    ("janeiro", 1, DAY_FIRST),
    ("fevereiro", 2, DAY_FIRST), ("fev", 2, DAY_FIRST),
    ("março", 3, DAY_FIRST),
    ("maio", 5, DAY_FIRST),
    ("junho", 6, DAY_FIRST),
    ("julho", 7, DAY_FIRST),
    ("setembro", 9, DAY_FIRST), ("set", 9, DAY_FIRST),
    ("outubro", 10, DAY_FIRST), ("out", 10, DAY_FIRST),
    ("novembro", 11, DAY_FIRST),
    ("dezembro", 12, DAY_FIRST),
    // it
    ("gennaio", 1, DAY_FIRST), ("gen", 1, DAY_FIRST),
    ("febbraio", 2, DAY_FIRST),
    ("aprile", 4, DAY_FIRST),
    ("maggio", 5, DAY_FIRST), ("mag", 5, DAY_FIRST),
    ("giugno", 6, DAY_FIRST), ("giu", 6, DAY_FIRST),
    ("luglio", 7, DAY_FIRST), ("lug", 7, DAY_FIRST),
    ("settembre", 9, DAY_FIRST),
    ("ottobre", 10, DAY_FIRST), ("ott", 10, DAY_FIRST),
    ("novembre", 11, DAY_FIRST),
    ("dicembre", 12, DAY_FIRST),
    // nl (januari/februari also sv)
    ("januari", 1, DAY_FIRST),
    ("februari", 2, DAY_FIRST),
    ("maart", 3, DAY_FIRST), ("mrt", 3, DAY_FIRST),
    ("mei", 5, DAY_FIRST),
    ("augustus", 8, DAY_FIRST),
    // da / nb / sv (shared forms)
    ("januar", 1, DAY_FIRST),
    ("februar", 2, DAY_FIRST),
    ("marts", 3, DAY_FIRST),
    ("maj", 5, DAY_FIRST),
    ("augusti", 8, DAY_FIRST),
    ("desember", 12, DAY_FIRST), ("des", 12, DAY_FIRST),
    // fi (format forms)
    ("tammikuuta", 1, DAY_FIRST), ("tammik", 1, DAY_FIRST),
    ("helmikuuta", 2, DAY_FIRST), ("helmik", 2, DAY_FIRST),
    ("maaliskuuta", 3, DAY_FIRST), ("maalisk", 3, DAY_FIRST),
    ("huhtikuuta", 4, DAY_FIRST), ("huhtik", 4, DAY_FIRST),
    ("toukokuuta", 5, DAY_FIRST), ("toukok", 5, DAY_FIRST),
    ("kesäkuuta", 6, DAY_FIRST), ("kesäk", 6, DAY_FIRST),
    ("heinäkuuta", 7, DAY_FIRST), ("heinäk", 7, DAY_FIRST),
    ("elokuuta", 8, DAY_FIRST), ("elo", 8, DAY_FIRST),
    ("syyskuuta", 9, DAY_FIRST), ("syysk", 9, DAY_FIRST),
    ("lokakuuta", 10, DAY_FIRST), ("lokak", 10, DAY_FIRST),
    ("marraskuuta", 11, DAY_FIRST), ("marrask", 11, DAY_FIRST),
    ("joulukuuta", 12, DAY_FIRST), ("jouluk", 12, DAY_FIRST),
    // pl (genitive/format forms)
    ("stycznia", 1, DAY_FIRST), ("sty", 1, DAY_FIRST),
    ("lutego", 2, DAY_FIRST), ("lut", 2, DAY_FIRST),
    ("marca", 3, DAY_FIRST),
    ("kwietnia", 4, DAY_FIRST), ("kwi", 4, DAY_FIRST),
    ("maja", 5, DAY_FIRST),
    ("czerwca", 6, DAY_FIRST), ("cze", 6, DAY_FIRST),
    ("lipca", 7, DAY_FIRST), ("lip", 7, DAY_FIRST),
    ("sierpnia", 8, DAY_FIRST), ("sie", 8, DAY_FIRST),
    ("września", 9, DAY_FIRST), ("wrz", 9, DAY_FIRST),
    ("października", 10, DAY_FIRST), ("paź", 10, DAY_FIRST),
    ("listopada", 11, DAY_FIRST), ("lis", 11, DAY_FIRST),
    ("grudnia", 12, DAY_FIRST), ("gru", 12, DAY_FIRST),
    // ru (genitive forms and the short ones)
    ("января", 1, DAY_FIRST), ("янв", 1, DAY_FIRST),
    ("февраля", 2, DAY_FIRST), ("февр", 2, DAY_FIRST), ("фев", 2, DAY_FIRST),
    ("марта", 3, DAY_FIRST), ("мар", 3, DAY_FIRST),
    ("апреля", 4, DAY_FIRST), ("апр", 4, DAY_FIRST),
    ("мая", 5, DAY_FIRST),
    ("июня", 6, DAY_FIRST), ("июн", 6, DAY_FIRST),
    ("июля", 7, DAY_FIRST), ("июл", 7, DAY_FIRST),
    ("августа", 8, DAY_FIRST), ("авг", 8, DAY_FIRST),
    ("сентября", 9, DAY_FIRST), ("сент", 9, DAY_FIRST), ("сен", 9, DAY_FIRST),
    ("октября", 10, DAY_FIRST), ("окт", 10, DAY_FIRST),
    ("ноября", 11, DAY_FIRST), ("нояб", 11, DAY_FIRST), ("ноя", 11, DAY_FIRST),
    ("декабря", 12, DAY_FIRST), ("дек", 12, DAY_FIRST),
    // tr
    ("ocak", 1, DAY_FIRST), ("oca", 1, DAY_FIRST),
    ("şubat", 2, DAY_FIRST), ("şub", 2, DAY_FIRST),
    ("mart", 3, DAY_FIRST),
    ("nisan", 4, DAY_FIRST), ("nis", 4, DAY_FIRST),
    ("mayıs", 5, DAY_FIRST),
    ("haziran", 6, DAY_FIRST), ("haz", 6, DAY_FIRST),
    ("temmuz", 7, DAY_FIRST), ("tem", 7, DAY_FIRST),
    ("ağustos", 8, DAY_FIRST), ("ağu", 8, DAY_FIRST), ("ağ", 8, DAY_FIRST),
    ("eylül", 9, DAY_FIRST), ("eyl", 9, DAY_FIRST),
    ("ekim", 10, DAY_FIRST), ("eki", 10, DAY_FIRST),
    ("kasım", 11, DAY_FIRST), ("kas", 11, DAY_FIRST),
    ("aralık", 12, DAY_FIRST), ("ara", 12, DAY_FIRST),
];

fn month_key(text: &str) -> String {
    text.to_lowercase().replace('.', "").trim().to_string()
}

/// `(month number, order flags)` for a normalized month name.
fn lookup_month(key: &str) -> Option<(u32, u8)> {
    MONTH_NAMES
        .iter()
        .find(|(name, _, _)| *name == key)
        .map(|(_, month, orders)| (*month, *orders))
}

// ---------------------------------------------------------------------------
// Text normalization and shape matchers
// ---------------------------------------------------------------------------

/// A zoned display value ends in "(PDT)" or "(GMT+2)". Returns the byte
/// range of the suffix and the offset it names (minutes east of UTC);
/// abbreviations like PDT strip without naming an offset.
fn time_zone_suffix(text: &str) -> Option<(usize, usize, Option<i64>)> {
    let trimmed = text.trim_end();
    if !trimmed.ends_with(')') {
        return None;
    }
    let open = trimmed.rfind('(')?;
    let inner = trimmed[open + 1..trimmed.len() - 1].trim();
    for prefix in ["GMT", "UTC"] {
        if let Some(rest) = inner.strip_prefix(prefix) {
            if rest.is_empty() {
                return Some((open, trimmed.len(), Some(0)));
            }
            let (sign, rest) = match rest.as_bytes().first() {
                Some(b'+') => (1i64, &rest[1..]),
                Some(b'-') => (-1i64, &rest[1..]),
                _ => return Some((open, trimmed.len(), Some(0))),
            };
            let (hours, mins) = match rest.split_once(':') {
                Some((h, m)) => (h.trim(), m.trim()),
                None => (rest.trim(), "0"),
            };
            let hours: i64 = hours.parse().ok()?;
            let mins: i64 = mins.parse().ok()?;
            // Untrusted text: an out-of-range offset is not a zone (and
            // `hours * 60` would overflow on a huge one).
            if !(0..=23).contains(&hours) || !(0..=59).contains(&mins) {
                return None;
            }
            return Some((open, trimmed.len(), Some(sign * (hours * 60 + mins))));
        }
    }
    if (2..=5).contains(&inner.len()) && inner.chars().all(|c| c.is_ascii_uppercase()) {
        return Some((open, trimmed.len(), None));
    }
    None
}

/// Strip a leading `@`, collapse whitespace runs, trim, and remove a
/// trailing zone suffix. Returns the text plus any fixed offset (minutes
/// east of UTC).
pub fn normalize(text: &str) -> (String, Option<i64>) {
    let stripped = text.trim_start_matches(|c: char| c.is_whitespace() || c == '@');
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    match time_zone_suffix(&collapsed) {
        Some((open, end, offset)) => {
            let mut without = String::with_capacity(collapsed.len());
            without.push_str(&collapsed[..open]);
            without.push_str(&collapsed[end..]);
            (without.trim_end().to_string(), offset)
        }
        None => (collapsed, None),
    }
}

/// Split a trailing ` 10:34`, ` 10:34:56`, ` 10:34 AM` or ` 下午2:30` off a date
/// (separator is one or more spaces or `T`). Returns `(date_text, time)`
/// with the time normalized to a 24-hour clock; commas go from the date,
/// matching the reference.
fn split_time(text: &str) -> (String, Option<(u32, u32, u32)>) {
    let mut rest = text.trim_end();
    // Optional AM/PM (with or without a separating space).
    let lower = rest.to_ascii_lowercase();
    let mut am_pm: i32 = 0;
    for (suffix, sign) in [(" am", -1i32), (" pm", 1)] {
        if lower.ends_with(suffix) {
            rest = &rest[..rest.len() - suffix.len()];
            am_pm = sign;
            break;
        }
    }
    if am_pm == 0 {
        for (suffix, sign) in [("am", -1i32), ("pm", 1)] {
            if lower.len() > suffix.len()
                && lower.ends_with(suffix)
                && lower.as_bytes()[lower.len() - suffix.len() - 1].is_ascii_digit()
            {
                rest = &rest[..rest.len() - suffix.len()];
                am_pm = sign;
                break;
            }
        }
    }
    // Optional `:SS` — only when a minutes colon precedes it, else the
    // one colon of `H:MM` would be eaten.
    let mut seconds = 0u32;
    if rest.len() >= 3
        && rest.as_bytes()[rest.len() - 3] == b':'
        && rest[..rest.len() - 3].contains(':')
    {
        if let Ok(s) = rest[rest.len() - 2..].parse::<u32>() {
            seconds = s;
            rest = &rest[..rest.len() - 3];
        }
    }
    // `H:M` at the end, preceded by one or more spaces / `T`.
    let Some(colon) = rest.rfind(':') else {
        return (date_part(text), None);
    };
    let minutes: u32 = match rest[colon + 1..].parse() {
        Ok(m) if m <= 59 => m,
        _ => return (date_part(text), None),
    };
    let mut h_start = colon;
    while h_start > 0 && colon - h_start < 2 && rest.as_bytes()[h_start - 1].is_ascii_digit() {
        h_start -= 1;
    }
    let hour: u32 = match rest[h_start..colon].parse() {
        Ok(h) => h,
        _ => return (date_part(text), None),
    };
    // The hour must follow a separator run of spaces or `T`.
    if h_start == 0 || !rest.is_char_boundary(h_start) {
        return (date_part(text), None);
    }
    // Chinese, Japanese and Korean write the half of the day before the
    // hour: `下午2:30`, `오후 2:30`.
    let mut before = &rest[..h_start];
    let mut separated = false;
    if am_pm == 0 {
        const HALVES: [(&str, i32); 6] = [
            ("上午", -1),
            ("午前", -1),
            ("오전", -1),
            ("下午", 1),
            ("午後", 1),
            ("오후", 1),
        ];
        for (word, sign) in HALVES {
            if let Some(date) = before.trim_end().strip_suffix(word) {
                before = date;
                am_pm = sign;
                separated = true;
                break;
            }
        }
    }
    match before.chars().next_back() {
        Some(' ') | Some('T') | Some('t') => {}
        Some(_) if separated => {}
        _ => return (date_part(text), None),
    }
    let hour = if am_pm != 0 {
        if !(1..=12).contains(&hour) {
            return (date_part(text), None);
        }
        let mut h = (hour % 12) as i32;
        if am_pm == 1 {
            h += 12;
        }
        h as u32
    } else if hour > 23 {
        return (date_part(text), None);
    } else {
        hour
    };
    if seconds > 59 {
        return (date_part(text), None);
    }
    let mut date = before.to_string();
    while matches!(date.chars().next_back(), Some(' ') | Some('T') | Some('t')) {
        date.pop();
    }
    (
        date.replace(',', "").trim().to_string(),
        Some((hour, minutes, seconds)),
    )
}

/// The reference keeps commas out of the date half of a display value.
fn date_part(text: &str) -> String {
    text.trim_end().replace(',', "").trim().to_string()
}

/// A named date: `11 janvier 2026`, `March 1, 2024`, `sept. 23`. Returns
/// `(day, month number, year?, month key)` — the key feeds order evidence.
fn named_date(text: &str) -> Option<(u32, u32, Option<i32>)> {
    named_date_full(text).map(|(day, month, year, _)| (day, month, year))
}

fn named_date_full(text: &str) -> Option<(u32, u32, Option<i32>, String)> {
    // Spanish and Portuguese write "11 de septiembre de 2026".
    let text = text.replace(" de ", " ");
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.len() < 2 {
        return None;
    }
    let is_day = |t: &str| (1..=2).contains(&t.len()) && t.chars().all(|c| c.is_ascii_digit());

    // Day-first: `11 janvier 2026` / `23 sept.`
    let day_text = tokens[0].trim_end_matches('.');
    if is_day(day_text) {
        let day: u32 = day_text.parse().unwrap();
        let (month_tokens, year) = split_year(&tokens[1..]);
        let month_text = month_tokens.join(" ");
        if let Some((month, _)) = lookup_month(&month_key(&month_text)) {
            return Some((day, month, year, month_key(&month_text)));
        }
    }
    // Month-first: `March 1 2024` / `sept. 23`. A trailing four-digit
    // token is the year; the day sits before it.
    let mut day_idx = tokens.len() - 1;
    let mut year = None;
    if tokens.len() >= 3 {
        let last = tokens[tokens.len() - 1];
        if last.len() == 4 && last.chars().all(|c| c.is_ascii_digit()) {
            year = last.parse().ok();
            day_idx = tokens.len() - 2;
        }
    }
    let day_text = tokens[day_idx];
    if is_day(day_text) {
        if let Ok(day) = day_text.parse::<u32>() {
            let month_text = tokens[..day_idx].join(" ");
            if let Some((month, _)) = lookup_month(&month_key(&month_text)) {
                return Some((day, month, year, month_key(&month_text)));
            }
        }
    }
    None
}

/// Split trailing tokens into `(month tokens, optional 4-digit year)`.
fn split_year<'a>(tokens: &'a [&'a str]) -> (&'a [&'a str], Option<i32>) {
    if tokens.len() >= 2 {
        let last = tokens[tokens.len() - 1];
        if last.len() == 4 && last.chars().all(|c| c.is_ascii_digit()) {
            return (&tokens[..tokens.len() - 1], last.parse().ok());
        }
    }
    (tokens, None)
}

/// Year-first numeric: `2026-10-12`, `2026.10.12`, `2026/10/12`,
/// `2026年10月12日`, `2026년 10월 12일`. The first separator may also be
/// a CJK year mark and the second a month mark, matching the reference
/// regex's two character classes.
fn year_first_date(text: &str) -> Option<(i32, u32, u32)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    if chars.len() < 8 {
        return None;
    }
    let digits_at = |idx: usize, max: usize| -> Option<(u32, usize)> {
        let mut end = idx;
        while end < chars.len() && end - idx < max && chars[end].1.is_ascii_digit() {
            end += 1;
        }
        if end == idx {
            return None;
        }
        let end_byte = if end < chars.len() {
            chars[end].0
        } else {
            text.len()
        };
        let value: u32 = text[chars[idx].0..end_byte].parse().ok()?;
        Some((value, end))
    };
    let (year, idx) = digits_at(0, 4)?;
    if year == 0 || chars[4].0 - chars[0].0 != 4 {
        return None;
    }
    let is_sep1 = |c: char| matches!(c, '/' | '.' | '-' | '年' | '년');
    let is_sep2 = |c: char| matches!(c, '/' | '.' | '-' | '月' | '월');
    if !is_sep1(chars[idx].1) {
        return None;
    }
    let mut idx = idx + 1;
    if chars.get(idx).map(|c| c.1) == Some(' ') {
        idx += 1;
    }
    let (month, next) = digits_at(idx, 2)?;
    let mut idx = next;
    let sep2 = chars.get(idx).map(|c| c.1)?;
    if !is_sep2(sep2) {
        return None;
    }
    idx += 1;
    if chars.get(idx).map(|c| c.1) == Some(' ') {
        idx += 1;
    }
    let (day, next) = digits_at(idx, 2)?;
    let mut idx = next;
    // Optional 日 / 일 terminator.
    if chars.get(idx).map(|c| c.1) == Some('日') || chars.get(idx).map(|c| c.1) == Some('일') {
        idx += 1;
    }
    if idx != chars.len() {
        return None;
    }
    if !valid_date(year as i32, month, day) {
        return None;
    }
    Some((year as i32, month, day))
}

/// Numeric `first/second/yyyy` with one repeated separator, returned in
/// source order.
fn numeric_date(text: &str) -> Option<(u32, u32, i32)> {
    let bytes = text.as_bytes();
    let run = |start: usize, max: usize| -> Option<usize> {
        let mut end = start;
        while end < bytes.len() && end - start < max && bytes[end].is_ascii_digit() {
            end += 1;
        }
        (end > start).then_some(end)
    };
    let first_end = run(0, 2)?;
    if !text.is_char_boundary(first_end) {
        return None;
    }
    let first: u32 = text[..first_end].parse().ok()?;
    // A bare `1` / `12` ends here; indexing would run past the end.
    let sep = *bytes.get(first_end)?;
    if !matches!(sep, b'/' | b'.' | b'-') {
        return None;
    }
    let second_start = first_end + 1;
    let second_end = run(second_start, 2)?;
    let second: u32 = text[second_start..second_end].parse().ok()?;
    if bytes.get(second_end) != Some(&sep) {
        return None;
    }
    let year_start = second_end + 1;
    let year_text = &text[year_start..];
    if year_text.len() != 4 || !year_text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let year: i32 = year_text.parse().ok()?;
    Some((first, second, year))
}

// ---------------------------------------------------------------------------
// Locale order + the parser
// ---------------------------------------------------------------------------

/// The `<html lang>` order evidence: the reference formats a sample date
/// per locale through `Intl.DateTimeFormat`; en-US writes month-first and
/// every other locale it loads writes day-first.
fn locale_order(language: &str) -> Option<DateOrder> {
    let lower = language.to_ascii_lowercase();
    let base = lower.split(['-', '_']).next()?;
    match base {
        "en" => {
            let region = lower.split(['-', '_']).nth(1).unwrap_or_default();
            if region == "us" || lower == "en" {
                Some(DateOrder::MonthFirst)
            } else {
                Some(DateOrder::DayFirst)
            }
        }
        "fr" | "de" | "es" | "pt" | "it" | "nl" | "da" | "sv" | "nb" | "fi" | "pl" | "ru"
        | "tr" => Some(DateOrder::DayFirst),
        _ => None,
    }
}

/// The export-wide date parser (port of `NotionDateParser`).
#[derive(Default)]
pub struct NotionDateParser {
    inferred_orders: RefCell<HashSet<DateOrder>>,
}

impl NotionDateParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// The indexing pass sees the whole export before any dates are
    /// written: scan every `table.properties` time reading for order
    /// evidence, plus the document language.
    pub fn observe(&self, root: &Handle) {
        if let Some(html) = dom_help::find_first(root, &["html"]) {
            if let Some(lang) = dom_help::get_attr(&html, "lang") {
                if let Some(order) = locale_order(&lang) {
                    self.inferred_orders.borrow_mut().insert(order);
                }
            }
        }
        for table in dom_help::find_all_where(root, "table", &|classes: &[String]| {
            classes.iter().any(|c| c == "properties")
        }) {
            for time in dom_help::find_all(&table, &["time"]) {
                self.observe_value(&notion_date_value(&time));
            }
        }
    }

    /// Record one value's order evidence (public so callers can feed
    /// readings without a DOM).
    pub fn observe_value(&self, value: &NotionDateValue) {
        let (text, _) = normalize(&value.text);
        let (date, _) = split_time(&text);
        if let Some((_day, _month, _year, month_name)) = named_date_full(&date) {
            if let Some((_, orders)) = lookup_month(&month_name) {
                // Shared names such as "September" do not identify a
                // numeric order.
                if orders.count_ones() == 1 && named_year_valid(&date) {
                    let order = if orders == DAY_FIRST {
                        DateOrder::DayFirst
                    } else {
                        DateOrder::MonthFirst
                    };
                    self.inferred_orders.borrow_mut().insert(order);
                }
            }
        }
        if let Some((first, second, year)) = numeric_date(&date) {
            if first > 12 && second <= 12 && valid_date(year, second, first) {
                self.inferred_orders
                    .borrow_mut()
                    .insert(DateOrder::DayFirst);
            }
            if second > 12 && first <= 12 && valid_date(year, first, second) {
                self.inferred_orders
                    .borrow_mut()
                    .insert(DateOrder::MonthFirst);
            }
        }
    }

    /// The wall-clock time as written, whatever zone it belongs to.
    pub fn parse(&self, value: &NotionDateValue, year: Option<i32>) -> Option<WallClock> {
        self.read(value, year)
    }

    /// The instant a value names, for file timestamps. Unzoned values are
    /// held as-if UTC so a daylight-saving gap in the importing machine's
    /// zone cannot move the time that was written.
    pub fn timestamp(&self, value: &NotionDateValue, year: Option<i32>) -> Option<i64> {
        let read = self.read(value, year)?;
        let naive = read.naive_ms();
        // Checked: `offset` is a public field a caller may fill with
        // anything, and overflow here is a debug-build panic.
        if read.zoned {
            naive.checked_sub(read.offset_secs.checked_mul(1000)?)
        } else if let Some(offset) = value.offset {
            naive.checked_sub(offset.checked_mul(60_000)?)
        } else {
            Some(naive)
        }
    }

    fn read(&self, value: &NotionDateValue, default_year: Option<i32>) -> Option<WallClock> {
        let default_year = default_year.unwrap_or_else(current_year);
        // Prefer the machine-readable value whenever the export provides
        // one.
        if let Some(datetime) = &value.datetime {
            if let Some(clock) = parse_iso(datetime) {
                return Some(clock);
            }
        }
        let (normalized, _) = normalize(&value.text);
        let (date, time) = split_time(&normalized);

        if let Some((day, month, named_year)) = named_date(&date) {
            return build_clock(named_year.unwrap_or(default_year), month, day, time);
        }
        if let Some((year, month, day)) = year_first_date(&date) {
            return build_clock(year, month, day, time);
        }
        if let Some((first, second, year)) = numeric_date(&date) {
            let order = match self.single_inferred_order() {
                Some(order) => Some(order),
                None => {
                    if first > 12 && second <= 12 && valid_date(year, second, first) {
                        Some(DateOrder::DayFirst)
                    } else if second > 12 && first <= 12 && valid_date(year, first, second) {
                        Some(DateOrder::MonthFirst)
                    } else if first == second {
                        // Day-first and month-first agree.
                        None
                    } else {
                        // Ambiguous with no evidence: not a date.
                        return None;
                    }
                }
            };
            let (day, month) = match order {
                Some(DateOrder::DayFirst) => (first, second),
                _ => (second, first),
            };
            return build_clock(year, month, day, time);
        }
        None
    }

    fn single_inferred_order(&self) -> Option<DateOrder> {
        let orders = self.inferred_orders.borrow();
        if orders.len() == 1 {
            orders.iter().next().copied()
        } else {
            None
        }
    }
}

/// Whether a named date's day fits its month (the validity half of the
/// reference's order-evidence check).
fn named_year_valid(date: &str) -> bool {
    let Some((day, month, year)) = named_date(date) else {
        return false;
    };
    valid_date(year.unwrap_or(2024), month, day)
}

fn build_clock(
    year: i32,
    month: u32,
    day: u32,
    time: Option<(u32, u32, u32)>,
) -> Option<WallClock> {
    if !valid_date(year, month, day) {
        return None;
    }
    let (hour, minute, second) = time.unwrap_or((0, 0, 0));
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some(WallClock {
        year,
        month,
        day,
        hour,
        minute,
        second,
        offset_secs: 0,
        zoned: false,
    })
}

fn current_year() -> i32 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    civil_year(now.div_euclid(86_400))
}

/// Parse an ISO `YYYY-MM-DD[ T]HH:MM[:SS[.fff]][Z|±HH[:]MM]` value,
/// keeping the wall clock and the encoded offset.
fn parse_iso(text: &str) -> Option<WallClock> {
    let bytes = text.as_bytes();
    let digits = |from: usize, to: usize| -> Option<u32> {
        let part = text.get(from..to)?;
        if part.chars().all(|c| c.is_ascii_digit()) {
            part.parse().ok()
        } else {
            None
        }
    };
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = digits(0, 4)? as i32;
    let month = digits(5, 7)?;
    let day = digits(8, 10)?;
    if !valid_date(year, month, day) {
        return None;
    }
    let (mut hour, mut minute, mut second) = (0u32, 0u32, 0u32);
    let mut time_end = 10usize;
    if bytes.len() > 10 {
        let sep = bytes[10];
        if sep != b'T' && sep != b't' && sep != b' ' {
            return None;
        }
        if bytes.len() < 16 || bytes[13] != b':' {
            return None;
        }
        hour = digits(11, 13)?;
        minute = digits(14, 16)?;
        if hour > 23 || minute > 59 {
            return None;
        }
        time_end = 16;
        if bytes.get(16) == Some(&b':') {
            second = digits(17, 19)?;
            if second > 59 {
                return None;
            }
            time_end = 19;
            if bytes.get(19) == Some(&b'.') {
                let mut i = 20;
                while bytes.get(i).is_some_and(|b| b.is_ascii_digit()) {
                    i += 1;
                }
                time_end = i;
            }
        }
    }
    let zone = &text[time_end..];
    let (offset_secs, zoned) = match zone {
        "" => (0i64, false),
        "Z" | "z" => (0i64, true),
        _ => {
            let (sign, digits_part) = match zone.as_bytes().first() {
                Some(b'+') => (1i64, &zone[1..]),
                Some(b'-') => (-1i64, &zone[1..]),
                _ => return None,
            };
            let (h, m) = match digits_part.split_once(':') {
                Some((h, m)) => (h, m),
                // `get` rather than slicing: four bytes need not be four
                // ASCII digits, and byte 2 may sit inside a character.
                None => match digits_part.len() {
                    2 => (digits_part, "00"),
                    4 => (digits_part.get(..2)?, digits_part.get(2..)?),
                    _ => return None,
                },
            };
            let hours: i64 = h.parse().ok()?;
            let minutes: i64 = m.parse().ok()?;
            // A huge offset would overflow `hours * 3600`; none is real.
            if !(0..=23).contains(&hours) || !(0..=59).contains(&minutes) {
                return None;
            }
            (sign * (hours * 3600 + minutes * 60), true)
        }
    };
    Some(WallClock {
        year,
        month,
        day,
        hour,
        minute,
        second,
        offset_secs,
        zoned,
    })
}

// ---------------------------------------------------------------------------
// `<time>` element readings
// ---------------------------------------------------------------------------

/// One `<time>` element's reading.
pub fn notion_date_value(time: &Handle) -> NotionDateValue {
    let text = dom_help::text_content(time);
    let (normalized, offset) = normalize(&text);
    NotionDateValue {
        text: normalized,
        datetime: dom_help::get_attr(time, "datetime").filter(|d| !d.trim().is_empty()),
        offset,
    }
}

/// A range may share one `<time>` (its text joins the ends with `→`), and
/// a same-day end may carry only its time.
pub fn notion_date_values(time: &Handle) -> Vec<NotionDateValue> {
    split_range(&notion_date_value(time))
}

/// Range splitting on a value directly.
pub fn split_range(value: &NotionDateValue) -> Vec<NotionDateValue> {
    let parts: Vec<String> = value.text.split('→').map(|p| normalize(p).0).collect();
    if parts.len() != 2 {
        return vec![value.clone()];
    }
    let (start, end) = (parts[0].clone(), parts[1].clone());
    // A machine-readable value describes the start; the end exists only as
    // text.
    let end_text = if looks_like_time(&end) {
        let (start_date, _) = split_time(&start);
        format!("{start_date} {end}")
    } else {
        end
    };
    vec![
        NotionDateValue {
            text: start,
            datetime: value.datetime.clone(),
            offset: value.offset,
        },
        NotionDateValue {
            text: end_text,
            ..Default::default()
        },
    ]
}

/// `^\d{1,2}:\d{2}` — a time-only range end.
fn looks_like_time(text: &str) -> bool {
    let bytes = text.trim().as_bytes();
    if bytes.first().is_none_or(|b| !b.is_ascii_digit()) {
        return false;
    }
    let mut idx = 0usize;
    while idx < 2 && bytes.get(idx).is_some_and(|b| b.is_ascii_digit()) {
        idx += 1;
    }
    if bytes.get(idx) != Some(&b':') {
        return false;
    }
    idx += 1;
    bytes.len() >= idx + 2
        && bytes[idx].is_ascii_digit()
        && bytes.get(idx + 1).is_some_and(|b| b.is_ascii_digit())
}

/// The year an export was made, when its archive mtime shows one. An
/// archive without timestamps reports the zip epoch, 1980.
pub fn export_year(modified_ms: Option<i64>) -> Option<i32> {
    let ms = modified_ms?;
    let date = crate::time::date_from_unix_ms(ms);
    let year: i32 = date.get(..4)?.parse().ok()?;
    (year > 1980).then_some(year)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(text: &str) -> NotionDateValue {
        NotionDateValue {
            text: text.to_string(),
            ..Default::default()
        }
    }

    fn parse(text: &str) -> Option<String> {
        NotionDateParser::new()
            .parse(&value(text), None)
            .map(|c| c.format())
    }

    #[test]
    fn every_locale_month_name_is_read() {
        for (text, month, day) in [
            ("11 mai 2024", 5, 11),
            ("3 mayo 2024", 5, 3),
            ("3 de junio de 2024", 6, 3),
            ("3 de julio de 2024", 7, 3),
            ("3 abr 2024", 4, 3),
            ("3. Juni 2024", 6, 3),
            ("3. Juli 2024", 7, 3),
            ("3 januari 2024", 1, 3),
            ("3 februari 2024", 2, 3),
            ("3 marca 2024", 3, 3),
            ("3 maja 2024", 5, 3),
            ("3 czerwca 2024", 6, 3),
            ("3 cze 2024", 6, 3),
            ("3 lipca 2024", 7, 3),
            ("3 lip 2024", 7, 3),
            ("3 января 2024", 1, 3),
            ("3 янв. 2024", 1, 3),
            ("3 февр. 2024", 2, 3),
            ("3 марта 2024", 3, 3),
            ("3 апр. 2024", 4, 3),
            ("3 окт. 2024", 10, 3),
            ("3 нояб. 2024", 11, 3),
            ("3 дек. 2024", 12, 3),
            ("5 mart 2024", 3, 5),
            ("5 marts 2024", 3, 5),
            ("3 desember 2024", 12, 3),
            ("3 des. 2024", 12, 3),
            ("3 Ağu 2024", 8, 3),
        ] {
            let value = NotionDateValue {
                text: format!("@{text}"),
                ..Default::default()
            };
            let read = NotionDateParser::new().parse(&value, None);
            let read = read.map(|clock| (clock.year, clock.month, clock.day));
            assert_eq!(read, Some((2024, month, day)), "{text}");
        }
    }

    #[test]
    fn half_day_words_before_the_time_are_read() {
        for (text, expected) in [
            ("2024年3月5日 下午2:30", "2024-03-05T14:30"),
            ("2024年3月5日 上午9:05", "2024-03-05T09:05"),
            ("2024年3月5日下午2:30", "2024-03-05T14:30"),
            ("2024年3月5日 下午 12:15", "2024-03-05T12:15"),
            ("2024年3月5日 上午12:15", "2024-03-05T00:15"),
            ("2024年3月5日 午後2:30", "2024-03-05T14:30"),
            ("2024년 3월 5일 오후 2:30", "2024-03-05T14:30"),
            ("2024년 3월 5일 오전 2:30", "2024-03-05T02:30"),
        ] {
            let value = NotionDateValue {
                text: text.to_string(),
                ..Default::default()
            };
            let read = NotionDateParser::new().parse(&value, None);
            assert_eq!(
                read.map(|c| c.format()).as_deref(),
                Some(expected),
                "{text}"
            );
        }
        // No such hour on a 12-hour clock.
        let value = NotionDateValue {
            text: "2024年3月5日 下午14:30".to_string(),
            ..Default::default()
        };
        assert_eq!(NotionDateParser::new().parse(&value, None), None);
    }

    #[test]
    fn english_dates() {
        assert_eq!(parse("@March 1, 2024").as_deref(), Some("2024-03-01"));
        assert_eq!(
            parse("September 19, 2026 10:34 AM").as_deref(),
            Some("2026-09-19T10:34")
        );
        assert_eq!(parse("2026-10-12").as_deref(), Some("2026-10-12"));
        // Ranges do not parse as one value; notion_date_values splits them.
        assert_eq!(parse("March 1, 2024 → March 5, 2024"), None);
    }

    #[test]
    fn french_and_other_dates() {
        assert_eq!(parse("11 janvier 2026").as_deref(), Some("2026-01-11"));
        assert_eq!(
            parse("19 septembre 2026 10:34").as_deref(),
            Some("2026-09-19T10:34")
        );
        let this_year = current_year();
        assert_eq!(
            parse("sept. 23").as_deref(),
            Some(format!("{this_year:04}-09-23")).as_deref()
        );
        assert_eq!(parse("11 März 2026").as_deref(), Some("2026-03-11"));
        assert_eq!(parse("11 septiembre 2026").as_deref(), Some("2026-09-11"));
        assert_eq!(
            parse("11 de septiembre de 2026").as_deref(),
            Some("2026-09-11")
        );
        assert_eq!(parse("11 января 2026").as_deref(), Some("2026-01-11"));
        assert_eq!(parse("2026年10月12日").as_deref(), Some("2026-10-12"));
        assert_eq!(
            parse("1 mars 2024 10:00").as_deref(),
            Some("2024-03-01T10:00")
        );
    }

    #[test]
    fn numeric_orders() {
        let parser = NotionDateParser::new();
        // Ambiguous: no evidence, none inferred.
        assert_eq!(parser.parse(&value("12/10/2026"), None), None);
        // Unambiguous day-first.
        assert_eq!(
            parser
                .parse(&value("18/09/2026"), None)
                .map(|c| c.format())
                .as_deref(),
            Some("2026-09-18")
        );
        // Unambiguous month-first.
        assert_eq!(
            parser
                .parse(&value("09/18/2026"), None)
                .map(|c| c.format())
                .as_deref(),
            Some("2026-09-18")
        );
        // Invalid dates add no evidence and stay unread.
        let blank = NotionDateParser::new();
        assert_eq!(blank.parse(&value("31/02/2026"), None), None);
        assert_eq!(blank.parse(&value("12/10/2026"), None), None);
    }

    #[test]
    fn evidence_from_later_pages_resolves_earlier_ones() {
        let parser = NotionDateParser::new();
        assert_eq!(parser.parse(&value("12/10/2026"), None), None);
        // A French day-first page lands the evidence.
        parser.observe_value(&value("11 janvier 2026"));
        assert_eq!(
            parser
                .parse(&value("12/10/2026"), None)
                .map(|c| c.format())
                .as_deref(),
            Some("2026-10-12")
        );
        // Conflicting evidence reverts to keep-as-text.
        let conflicting = NotionDateParser::new();
        conflicting.observe_value(&value("18/09/2026"));
        conflicting.observe_value(&value("09/18/2026"));
        assert_eq!(conflicting.parse(&value("12/10/2026"), None), None);
    }

    #[test]
    fn iso_datetime_attr_wins() {
        let v = NotionDateValue {
            text: "12/10/2026".into(),
            datetime: Some("2026-10-12T10:34:00+02:00".into()),
            offset: None,
        };
        let parser = NotionDateParser::new();
        let clock = parser.parse(&v, None).unwrap();
        assert_eq!(clock.format(), "2026-10-12T10:34");
        assert!(clock.zoned);
        // Instant: 10:34+02:00 = 08:34Z.
        assert_eq!(parser.timestamp(&v, None), Some(1_791_794_040_000));

        // Unzoned ISO keeps its wall clock.
        let v = NotionDateValue {
            text: "12/10/2026".into(),
            datetime: Some("2026-10-12T09:05:00".into()),
            offset: None,
        };
        let clock = parser.parse(&v, None).unwrap();
        assert_eq!(clock.format(), "2026-10-12T09:05");
        assert!(!clock.zoned);
    }

    #[test]
    fn zone_suffixes() {
        let (text, offset) = normalize("March 1, 2024 10:00 AM (PDT)");
        assert_eq!(text, "March 1, 2024 10:00 AM");
        assert_eq!(offset, None);
        let (text, offset) = normalize("1 mars 2024 10:00 (GMT+2)");
        assert_eq!(text, "1 mars 2024 10:00");
        assert_eq!(offset, Some(120));
        let (text, offset) = normalize("March 1, 2024 10:00 AM (UTC-5:30)");
        assert_eq!(text, "March 1, 2024 10:00 AM");
        assert_eq!(offset, Some(-330));
    }

    #[test]
    fn displayed_offsets_keep_wall_clock_for_properties() {
        let parser = NotionDateParser::new();
        // A real <time> reading carries the offset from its zone suffix.
        let reading = |text: &str| {
            let (normalized, offset) = normalize(text);
            NotionDateValue {
                text: normalized,
                datetime: None,
                offset,
            }
        };
        let clock = parser
            .parse(&reading("1 mars 2024 10:00 (GMT+2)"), None)
            .unwrap();
        assert_eq!(clock.format(), "2024-03-01T10:00");
        // But the timestamp honors the offset: 10:00+02:00 = 08:00Z.
        assert_eq!(
            parser
                .timestamp(&reading("1 mars 2024 10:00 (GMT+2)"), None)
                .unwrap(),
            crate::time::unix_ms_from_iso8601("2024-03-01T08:00:00Z").unwrap()
        );
    }

    #[test]
    fn ranges_split() {
        let parts = split_range(&value("March 1, 2024 → March 5, 2024"));
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].text, "March 1, 2024");
        assert_eq!(parts[1].text, "March 5, 2024");

        let parts = split_range(&value("March 1, 2024 10:00 AM → 11:00 AM"));
        // The same-day end keeps the (comma-stripped) start date.
        assert_eq!(parts[1].text, "March 1 2024 11:00 AM");

        // A datetime attribute describes the start only.
        let v = NotionDateValue {
            text: "March 1, 2024 → March 5, 2024".into(),
            datetime: Some("2024-03-01".into()),
            offset: None,
        };
        let parts = split_range(&v);
        assert_eq!(parts[0].datetime.as_deref(), Some("2024-03-01"));
        assert_eq!(parts[1].datetime, None);
    }

    #[test]
    fn unreadable_dates_stay_unread() {
        assert_eq!(parse("not a date"), None);
        assert_eq!(parse("31 février 2026"), None);
        // Ambiguous without evidence.
        assert_eq!(parse("12/10/2026"), None);
    }

    #[test]
    fn export_year_ignores_zip_epoch() {
        assert_eq!(export_year(None), None);
        // 1980-01-01 is the zip epoch.
        assert_eq!(export_year(Some(315_532_800_000)), None);
        // 2024-01-01.
        assert_eq!(export_year(Some(1_704_067_200_000)), Some(2024));
    }

    #[test]
    fn language_evidence() {
        assert_eq!(locale_order("fr"), Some(DateOrder::DayFirst));
        assert_eq!(locale_order("en-US"), Some(DateOrder::MonthFirst));
        assert_eq!(locale_order("en"), Some(DateOrder::MonthFirst));
        assert_eq!(locale_order("en-GB"), Some(DateOrder::DayFirst));
        assert_eq!(locale_order("de"), Some(DateOrder::DayFirst));
    }
}

#[cfg(test)]
#[path = "dates_hardening_tests.rs"]
mod hardening_tests;
