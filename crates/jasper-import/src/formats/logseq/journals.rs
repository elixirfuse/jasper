//! Journal dates: Logseq date-format tokens, filename-to-ISO parsing,
//! and the journal-date link passes (port of `journals.ts`). A small
//! formatter/parser replaces the reference's `moment` usage.

use super::codescope::outside_markdown_code;
use crate::scan::ForwardFind;

const MONTHS: [(&str, u32); 12] = [
    ("jan", 1),
    ("feb", 2),
    ("mar", 3),
    ("apr", 4),
    ("may", 5),
    ("jun", 6),
    ("jul", 7),
    ("aug", 8),
    ("sep", 9),
    ("oct", 10),
    ("nov", 11),
    ("dec", 12),
];

const MONTH_NAMES: [&str; 12] = [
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

const WEEKDAY_NAMES: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

fn month_from_prefix(prefix: &str) -> Option<u32> {
    let lower = prefix.to_lowercase();
    let first = lower.get(0..3)?;
    MONTHS
        .iter()
        .find(|(name, _)| *name == first)
        .map(|(_, number)| *number)
}

fn pad(n: u32) -> String {
    format!("{n:0>2}")
}

fn valid_ymd(y: i32, m: u32, d: u32) -> bool {
    (1..=12).contains(&m) && (1..=31).contains(&d) && y >= 0
}

/// `YYYY-MM-DD` for a civil date (proleptic Gregorian).
pub(crate) fn iso_from_ymd(y: i32, m: u32, d: u32) -> String {
    format!("{y:0>4}-{:0>2}-{:0>2}", m, d)
}

/// 0 = Sunday .. 6 = Saturday (Sakamoto's method).
fn weekday(y: i32, m: u32, d: u32) -> u32 {
    let tab: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    let value = y + y / 4 - y / 100 + y / 400 + tab[(m - 1) as usize] + d as i32;
    (value.rem_euclid(7)) as u32
}

fn ordinal_suffix(d: u32) -> &'static str {
    if d % 100 >= 11 && d % 100 <= 13 {
        "th"
    } else {
        match d % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        }
    }
}

/// A parsed moment-style format: the tokens a converted Logseq format
/// can emit.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MomentToken {
    Year4,
    Year2,
    MonthNum2,
    MonthNum,
    MonthName,
    MonthShort,
    DayNum2,
    DayNum,
    DayOrdinal,
    WeekdayFull,
    WeekdayShort,
    Literal(String),
}

/// Map Logseq date-format tokens onto moment-style tokens (longest
/// token wins), keeping quoted literals intact.
pub(crate) fn logseq_date_format_to_moment(format: &str) -> String {
    const TOKENS: [(&str, &str); 19] = [
        ("yyyy", "YYYY"),
        ("yyy", "YYYY"),
        ("yy", "YY"),
        ("y", "YYYY"),
        ("EEEE", "dddd"),
        ("EEE", "ddd"),
        ("EE", "ddd"),
        ("E", "ddd"),
        ("LLLL", "MMMM"),
        ("LLL", "MMM"),
        ("LL", "MM"),
        ("L", "M"),
        ("MMMM", "MMMM"),
        ("MMM", "MMM"),
        ("MM", "MM"),
        ("M", "M"),
        ("do", "Do"),
        ("dd", "DD"),
        ("d", "D"),
    ];
    // Sorted longest first so `MMMM` matches before `MMM`.
    let mut tokens: Vec<(&str, &str)> = TOKENS.to_vec();
    tokens.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));

    let chars: Vec<char> = format.chars().collect();
    let mut result = String::new();
    let mut literal = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '\'' {
            if chars.get(i + 1) == Some(&'\'') {
                literal.push('\'');
                i += 2;
                continue;
            }
            // Quoted section: everything to the next quote is literal.
            let mut end = None;
            for (off, c) in chars[i + 1..].iter().enumerate() {
                if *c == '\'' {
                    end = Some(i + 1 + off);
                    break;
                }
            }
            match end {
                Some(end) => {
                    literal.extend(&chars[i + 1..end]);
                    i = end + 1;
                }
                None => {
                    literal.extend(&chars[i + 1..]);
                    i = chars.len();
                }
            }
            continue;
        }
        if !literal.is_empty() {
            result.push('[');
            result.push_str(&literal.replace(']', "\\]"));
            result.push(']');
            literal.clear();
        }
        let rest: String = chars[i..].iter().collect();
        let matched = tokens.iter().find(|(from, _)| rest.starts_with(from));
        if let Some((from, to)) = matched {
            result.push_str(to);
            i += from.chars().count();
        } else {
            result.push(chars[i]);
            i += 1;
        }
    }
    if !literal.is_empty() {
        result.push('[');
        result.push_str(&literal.replace(']', "\\]"));
        result.push(']');
    }
    result
}

fn parse_moment_format(format: &str) -> Vec<MomentToken> {
    let chars: Vec<char> = format.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let rest: String = chars[i..].iter().collect();
        let (len, token) = if rest.starts_with("dddd") {
            (4, MomentToken::WeekdayFull)
        } else if rest.starts_with("MMMM") {
            (4, MomentToken::MonthName)
        } else if rest.starts_with("YYYY") {
            (4, MomentToken::Year4)
        } else if rest.starts_with("ddd") {
            (3, MomentToken::WeekdayShort)
        } else if rest.starts_with("MMM") {
            (3, MomentToken::MonthShort)
        } else if rest.starts_with("Do") {
            (2, MomentToken::DayOrdinal)
        } else if rest.starts_with("YY") {
            (2, MomentToken::Year2)
        } else if rest.starts_with("MM") {
            (2, MomentToken::MonthNum2)
        } else if rest.starts_with("DD") {
            (2, MomentToken::DayNum2)
        } else if rest.starts_with('M') {
            (1, MomentToken::MonthNum)
        } else if rest.starts_with('D') {
            (1, MomentToken::DayNum)
        } else if rest.starts_with('Y') {
            (1, MomentToken::Year4)
        } else if rest.starts_with('[') {
            // `[...]` literal; `\]` keeps a bracket.
            let mut literal = String::new();
            let mut j = i + 1;
            let mut closed = false;
            while j < chars.len() {
                if chars[j] == '\\' && chars.get(j + 1) == Some(&']') {
                    literal.push(']');
                    j += 2;
                    continue;
                }
                if chars[j] == ']' {
                    closed = true;
                    break;
                }
                literal.push(chars[j]);
                j += 1;
            }
            tokens.push(MomentToken::Literal(literal));
            i = if closed { j + 1 } else { j };
            continue;
        } else {
            // Any other character is literal; merge with the previous
            // literal run.
            let ch = chars[i];
            match tokens.last_mut() {
                Some(MomentToken::Literal(text)) => text.push(ch),
                _ => tokens.push(MomentToken::Literal(ch.to_string())),
            }
            i += 1;
            continue;
        };
        tokens.push(token);
        i += len;
    }
    tokens
}

fn digits(text: &[char], at: usize, max: usize) -> Option<(u32, usize)> {
    let mut value = 0u32;
    let mut count = 0usize;
    while at + count < text.len() && count < max && text[at + count].is_ascii_digit() {
        value = value * 10 + text[at + count].to_digit(10)?;
        count += 1;
    }
    if count == 0 {
        return None;
    }
    Some((value, count))
}

/// Format a civil date through parsed moment-style tokens.
fn format_moment_date(tokens: &[MomentToken], y: i32, m: u32, d: u32) -> String {
    let mut out = String::new();
    for token in tokens {
        match token {
            MomentToken::Year4 => out.push_str(&format!("{y:0>4}")),
            MomentToken::Year2 => out.push_str(&format!("{:0>2}", y.rem_euclid(100))),
            MomentToken::MonthNum2 => out.push_str(&pad(m)),
            MomentToken::MonthNum => out.push_str(&m.to_string()),
            MomentToken::MonthName => {
                out.push_str(MONTH_NAMES[(m as usize - 1) % 12]);
            }
            MomentToken::MonthShort => {
                out.push_str(&MONTH_NAMES[(m as usize - 1) % 12][..3]);
            }
            MomentToken::DayNum2 => out.push_str(&pad(d)),
            MomentToken::DayNum => out.push_str(&d.to_string()),
            MomentToken::DayOrdinal => {
                out.push_str(&d.to_string());
                out.push_str(ordinal_suffix(d));
            }
            MomentToken::WeekdayFull => {
                let w = weekday(y, m, d) as usize;
                out.push_str(WEEKDAY_NAMES[w]);
            }
            MomentToken::WeekdayShort => {
                let w = weekday(y, m, d) as usize;
                out.push_str(&WEEKDAY_NAMES[w][..3]);
            }
            MomentToken::Literal(text) => out.push_str(text),
        }
    }
    out
}

/// Strictly parse text against parsed moment-style tokens.
fn parse_moment_date(tokens: &[MomentToken], text: &str) -> Option<(i32, u32, u32)> {
    let chars: Vec<char> = text.chars().collect();
    let mut at = 0usize;
    let mut year = None;
    let mut month = None;
    let mut day = None;
    for token in tokens {
        match token {
            MomentToken::Literal(literal) => {
                let lchars: Vec<char> = literal.chars().collect();
                if at + lchars.len() > chars.len() || chars[at..at + lchars.len()] != lchars[..] {
                    return None;
                }
                at += lchars.len();
            }
            MomentToken::Year4 => {
                let (value, used) = digits(&chars, at, 4)?;
                year = Some(value as i32);
                at += used;
            }
            MomentToken::Year2 => {
                let (value, used) = digits(&chars, at, 2)?;
                if used != 2 {
                    return None;
                }
                year = Some(2000 + value as i32);
                at += used;
            }
            MomentToken::MonthNum2 | MomentToken::MonthNum => {
                let (value, used) = digits(&chars, at, 2)?;
                month = Some(value);
                at += used;
            }
            MomentToken::DayNum2 | MomentToken::DayNum => {
                let (value, used) = digits(&chars, at, 2)?;
                day = Some(value);
                at += used;
            }
            MomentToken::DayOrdinal => {
                let (value, used) = digits(&chars, at, 2)?;
                day = Some(value);
                at += used;
                for suffix in ["st", "nd", "rd", "th"] {
                    let schars: Vec<char> = suffix.chars().collect();
                    if at + 2 <= chars.len()
                        && chars[at..at + 2].iter().eq(schars
                            .iter()
                            .map(|c| c.to_ascii_lowercase())
                            .collect::<Vec<char>>()
                            .iter())
                    {
                        at += 2;
                        break;
                    }
                    let upper: Vec<char> = suffix.to_uppercase().chars().collect();
                    if at + 2 <= chars.len() && chars[at..at + 2] == upper[..] {
                        at += 2;
                        break;
                    }
                }
            }
            MomentToken::MonthName => {
                let lower: String = chars[at..]
                    .iter()
                    .take_while(|c| c.is_alphabetic())
                    .collect::<String>()
                    .to_lowercase();
                let mut matched = None;
                for (index, name) in MONTH_NAMES.iter().enumerate() {
                    if lower.starts_with(&name.to_lowercase()) {
                        matched = Some((index as u32 + 1, name.len()));
                        break;
                    }
                }
                let (value, used) = matched?;
                month = Some(value);
                at += used;
            }
            MomentToken::MonthShort => {
                if at + 3 > chars.len() {
                    return None;
                }
                let prefix: String = chars[at..at + 3].iter().collect::<String>().to_lowercase();
                month = Some(month_from_prefix(&prefix)?);
                at += 3;
            }
            MomentToken::WeekdayFull | MomentToken::WeekdayShort => {
                // Weekdays validate but carry no date value here.
                let lower: String = chars[at..]
                    .iter()
                    .take_while(|c| c.is_alphabetic())
                    .collect::<String>()
                    .to_lowercase();
                let mut matched = 0usize;
                for name in WEEKDAY_NAMES.iter() {
                    let name = name.to_lowercase();
                    if lower.starts_with(&name) {
                        matched = name.len();
                        break;
                    }
                    if lower.starts_with(&name[..3]) {
                        matched = 3;
                        break;
                    }
                }
                if matched == 0 {
                    return None;
                }
                at += matched;
            }
        }
    }
    Some((year?, month?, day?))
}

/// ISO date a journal file name stands for, honoring a configured
/// Logseq filename format before the default `yyyy_MM_dd[-]` shapes.
pub(crate) fn journal_filename_to_iso(
    basename: &str,
    source_format: Option<&str>,
) -> Option<String> {
    if let Some(source_format) = source_format {
        let tokens = parse_moment_format(&logseq_date_format_to_moment(source_format));
        if let Some((y, m, d)) = parse_moment_date(&tokens, basename) {
            if valid_ymd(y, m, d) {
                return Some(iso_from_ymd(y, m, d));
            }
            return None;
        }
    }
    let parts: Vec<&str> = basename
        .split(['_', '-'])
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() != 3 {
        return None;
    }
    let y: i32 = parts[0].parse().ok()?;
    let mo: u32 = parts[1].parse().ok()?;
    let d: u32 = parts[2].parse().ok()?;
    // The reference checks ranges only; `2024_02_31` stays a date.
    let digits_ok = parts[0].len() == 4 && parts[1].len() <= 2 && parts[2].len() <= 2;
    if !digits_ok || !valid_ymd(y, mo, d) {
        return None;
    }
    Some(iso_from_ymd(y, mo, d))
}

/// ISO date a Logseq prose date (`Jan 15th, 2024`) stands for.
pub(crate) fn logseq_date_to_iso(text: &str) -> Option<String> {
    let trimmed = text.trim();
    // `(Month[a-z]*)` then optional `.`, ` `, day, optional ordinal,
    // optional `,`, ` `, 4-digit year.
    let chars: Vec<char> = trimmed.chars().collect();
    let mut month_at = 0usize;
    while month_at < chars.len() && chars[month_at].is_alphabetic() {
        month_at += 1;
    }
    if month_at < 3 {
        return None;
    }
    let month_prefix: String = chars[..month_at].iter().collect();
    let month = month_from_prefix(&month_prefix[..3].to_lowercase())?;
    // The regex requires the rest to be lowercase letters up to here;
    // verify the whole alphabetic run is `Month` plus `[a-z]*`.
    if !chars[3..month_at].iter().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    let mut at = month_at;
    if chars.get(at) == Some(&'.') {
        at += 1;
    }
    if chars.get(at) != Some(&' ') {
        return None;
    }
    at += 1;
    let mut day = 0u32;
    let mut count = 0usize;
    while count < 2 && chars.get(at + count).is_some_and(|c| c.is_ascii_digit()) {
        day = day * 10 + chars[at + count].to_digit(10)?;
        count += 1;
    }
    if count == 0 {
        return None;
    }
    at += count;
    for suffix in ["st", "nd", "rd", "th"] {
        let sc: Vec<char> = suffix.chars().collect();
        if at + 2 <= chars.len() && chars[at..at + 2] == sc[..] {
            at += 2;
            break;
        }
    }
    if chars.get(at) == Some(&',') {
        at += 1;
    }
    if chars.get(at) != Some(&' ') {
        return None;
    }
    at += 1;
    if chars.len() - at != 4 || !chars[at..].iter().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let year: i32 = chars[at..].iter().collect::<String>().parse().ok()?;
    if !valid_ymd(year, month, day) {
        return None;
    }
    Some(iso_from_ymd(year, month, day))
}

/// `[[Jan 15th, 2024]]`-style journal links become ISO date links.
pub(crate) fn convert_journal_date_links(content: &str) -> String {
    outside_markdown_code(content, &mut |segment| {
        let bytes = segment.as_bytes();
        let mut out = String::with_capacity(segment.len());
        let mut closer = ForwardFind::new("]]");
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'[' && bytes.get(i + 1) == Some(&b'[') {
                // The link text ends at the first `]]`; slicing to it keeps
                // each attempt from rescanning the rest of the note.
                let link = closer.find(segment, i + 2).map(|c| &segment[i..c + 2]);
                if let Some((end, iso)) = link.and_then(match_date_link) {
                    out.push_str("[[");
                    out.push_str(&iso);
                    out.push_str("]]");
                    i += end;
                    continue;
                }
            }
            let ch_len = segment[i..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(1);
            out.push_str(&segment[i..i + ch_len]);
            i += ch_len;
        }
        out
    })
}

const MAX_DATE_LINK_BYTES: usize = 64;

/// `(end offset, iso)` of a `[[Month day, year]]` link at the text start.
fn match_date_link(text: &str) -> Option<(usize, String)> {
    // A month name, day and year fit well inside this; a longer link is
    // not a date. Checked before any search: scanning the link per `[[`
    // sharing one far `]]` was quadratic.
    let mut end = text.len().min(MAX_DATE_LINK_BYTES + 4);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let text = &text[..end];
    let inner_end = text.get(2..)?.find("]]")? + 2;
    let inner = &text[2..inner_end];
    let chars: Vec<char> = inner.chars().collect();
    let mut at = 0usize;
    while at < chars.len() && chars[at].is_alphabetic() {
        at += 1;
    }
    if at < 3 {
        return None;
    }
    let month = month_from_prefix(&chars[..3].iter().collect::<String>().to_lowercase())?;
    if !chars[3..at].iter().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    let mut rest = &chars[at..];
    if rest.first() == Some(&'.') {
        rest = &rest[1..];
    }
    let space = rest.first().filter(|c| **c == ' ')?;
    let _ = space;
    rest = &rest[1..];
    let mut day = 0u32;
    let mut count = 0usize;
    while count < rest.len() && count < 2 && rest[count].is_ascii_digit() {
        day = day * 10 + rest[count].to_digit(10)?;
        count += 1;
    }
    if count == 0 {
        return None;
    }
    rest = &rest[count..];
    for suffix in ["st", "nd", "rd", "th"] {
        let sc: Vec<char> = suffix.chars().collect();
        if rest.len() >= 2 && rest[0..2] == sc[..] {
            rest = &rest[2..];
            break;
        }
    }
    if rest.first() == Some(&',') {
        rest = &rest[1..];
    }
    if rest.first() != Some(&' ') {
        return None;
    }
    rest = &rest[1..];
    if rest.len() != 4 || !rest.iter().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let year: i32 = rest.iter().collect::<String>().parse().ok()?;
    if !valid_ymd(year, month, day) {
        return None;
    }
    Some((inner_end + 2, iso_from_ymd(year, month, day)))
}

/// Rewrite `[[iso]]` links through `format_iso` (the reference's
/// `reformatDateLinks`; inert here because this engine's daily-note
/// format is always ISO, kept for the port's completeness and tests).
#[allow(dead_code)]
pub(crate) fn reformat_date_links(
    content: &str,
    format_iso: &mut dyn FnMut(&str) -> Option<String>,
) -> String {
    outside_markdown_code(content, &mut |segment| {
        let bytes = segment.as_bytes();
        let mut out = String::with_capacity(segment.len());
        let mut closer = ForwardFind::new("]]");
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'[' && bytes.get(i + 1) == Some(&b'[') {
                let link = closer.find(segment, i + 2).map(|c| &segment[i..c + 2]);
                if let Some((end, replacement)) =
                    link.and_then(|link| match_iso_link(link, format_iso))
                {
                    out.push_str(&replacement);
                    i += end;
                    continue;
                }
            }
            let ch_len = segment[i..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(1);
            out.push_str(&segment[i..i + ch_len]);
            i += ch_len;
        }
        out
    })
}

#[allow(dead_code)]
fn match_iso_link(
    text: &str,
    format_iso: &mut dyn FnMut(&str) -> Option<String>,
) -> Option<(usize, String)> {
    let inner_end = text[2..].find("]]")? + 2;
    let inner = &text[2..inner_end];
    let iso: String = inner.chars().take(10).collect();
    if iso.len() != 10
        || !iso.chars().enumerate().all(|(idx, c)| {
            if matches!(idx, 4 | 7) {
                c == '-'
            } else {
                c.is_ascii_digit()
            }
        })
    {
        return None;
    }
    let anchor = &inner[10..];
    // An anchor must start `#` and hold no `]`.
    if !anchor.is_empty() && !anchor.starts_with('#') {
        return None;
    }
    let formatted = format_iso(&iso)?;
    let mut replacement = format!("[[{formatted}");
    replacement.push_str(anchor);
    replacement.push_str("]]");
    Some((inner_end + 2, replacement))
}

/// Format an ISO date through a Logseq date-format string.
pub(crate) fn format_iso_with_logseq_format(iso: &str, logseq_format: &str) -> Option<String> {
    let (y, m, d) = parse_iso(iso)?;
    let tokens = parse_moment_format(&logseq_date_format_to_moment(logseq_format));
    Some(format_moment_date(&tokens, y, m, d))
}

/// `(y, m, d)` of a strict `YYYY-MM-DD` string.
pub(crate) fn parse_iso(iso: &str) -> Option<(i32, u32, u32)> {
    let bytes = iso.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    if !bytes
        .iter()
        .enumerate()
        .all(|(idx, b)| matches!(idx, 4 | 7) || b.is_ascii_digit())
    {
        return None;
    }
    let y: i32 = iso[..4].parse().ok()?;
    let m: u32 = iso[5..7].parse().ok()?;
    let d: u32 = iso[8..10].parse().ok()?;
    if !valid_ymd(y, m, d) {
        return None;
    }
    Some((y, m, d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_logseq_formats_to_moment_tokens() {
        assert_eq!(logseq_date_format_to_moment("yyyy_MM_dd"), "YYYY_MM_DD");
        assert_eq!(logseq_date_format_to_moment("dd-MM-yyyy"), "DD-MM-YYYY");
        assert_eq!(logseq_date_format_to_moment("yyyy/MM/dd"), "YYYY/MM/DD");
        assert_eq!(logseq_date_format_to_moment("MMM do, yyyy"), "MMM Do, YYYY");
        assert_eq!(logseq_date_format_to_moment("EEE, LLL d"), "ddd, MMM D");
        // Quoted literals survive.
        assert_eq!(
            logseq_date_format_to_moment("yyyy 'week' w"),
            "YYYY [week] w"
        );
    }

    #[test]
    fn parses_journal_filenames() {
        assert_eq!(
            journal_filename_to_iso("2024_06_15", None),
            Some("2024-06-15".to_string())
        );
        assert_eq!(
            journal_filename_to_iso("2024-6-5", None),
            Some("2024-06-05".to_string())
        );
        assert_eq!(journal_filename_to_iso("2024_13_15", None), None);
        assert_eq!(journal_filename_to_iso("junk", None), None);
        assert_eq!(
            journal_filename_to_iso("15-06-2024", Some("dd-MM-yyyy")),
            Some("2024-06-15".to_string())
        );
        assert_eq!(
            journal_filename_to_iso("2024/06/15", Some("yyyy/MM/dd")),
            Some("2024-06-15".to_string())
        );
    }

    #[test]
    fn parses_and_formats_prose_dates() {
        assert_eq!(
            logseq_date_to_iso("Jan 15th, 2024"),
            Some("2024-01-15".to_string())
        );
        assert_eq!(
            logseq_date_to_iso("Aug 30th, 2024"),
            Some("2024-08-30".to_string())
        );
        assert_eq!(
            logseq_date_to_iso("Dec 2nd, 2023"),
            Some("2023-12-02".to_string())
        );
        assert_eq!(logseq_date_to_iso("Not a date"), None);
        assert_eq!(logseq_date_to_iso("Jan 15th, 2024 extra"), None);
    }

    #[test]
    fn converts_journal_date_links() {
        assert_eq!(
            convert_journal_date_links("from [[Jan 15th, 2024]] and [[Feb 2nd, 2024]]"),
            "from [[2024-01-15]] and [[2024-02-02]]"
        );
        // Invalid dates stay as written.
        assert_eq!(
            convert_journal_date_links("[[Foo 15th, 2024]]"),
            "[[Foo 15th, 2024]]"
        );
        // Inside code spans links stay.
        assert_eq!(
            convert_journal_date_links("`[[Jan 15th, 2024]]`"),
            "`[[Jan 15th, 2024]]`"
        );
    }

    #[test]
    fn reformats_iso_links() {
        let out = reformat_date_links(
            "see [[2024-06-15]] and [[2024-06-15#^abc]] and [[nope]]",
            &mut |iso| {
                if iso == "2024-06-15" {
                    Some("June 2024".to_string())
                } else {
                    None
                }
            },
        );
        assert_eq!(out, "see [[June 2024]] and [[June 2024#^abc]] and [[nope]]");
    }

    #[test]
    fn formats_titles_from_iso() {
        assert_eq!(
            format_iso_with_logseq_format("2024-06-15", "MMM do, yyyy"),
            Some("Jun 15th, 2024".to_string())
        );
        assert_eq!(
            format_iso_with_logseq_format("2024-06-15", "dd MMM yyyy"),
            Some("15 Jun 2024".to_string())
        );
    }
}
