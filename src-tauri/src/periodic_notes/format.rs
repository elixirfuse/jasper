//! Moment-style token formatting, validation, and round-trip parsing for Periodic Notes.

use jasper_core::security::validate_vault_rel_path;

use super::{CivilDate, Period, PeriodConfig};
use crate::VaultError;

const MONTHS_FULL: [&str; 12] = [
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
const MONTHS_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const DAYS_FULL: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const DAYS_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

const TOKENS: &[&str] = &[
    "YYYY", "GGGG", "gggg", "MMMM", "dddd", "MMM", "ddd", "YY", "GG", "gg", "MM", "DD", "WW", "ww",
    "HH", "mm", "ss", "M", "D", "W", "w", "Q",
];

#[derive(Debug, Clone)]
enum FmtPart {
    Literal(String),
    Token(&'static str),
}

/// True if `fmt` is safe and bounded as a periodic note filename format.
pub fn is_valid_periodic_format(fmt: &str) -> bool {
    let trimmed = fmt.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 64 {
        return false;
    }
    if trimmed.chars().any(char::is_control) {
        return false;
    }
    if trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains("//")
    {
        return false;
    }
    // A dot-prefixed component (literal `.x` or escaped `[.x]`) would place
    // notes under `.jasper/` or another hidden folder that the tree and
    // watcher skip; imports refuse those components for the same reason.
    if trimmed
        .split('/')
        .any(|c| c.starts_with('.') || c.starts_with("[."))
    {
        return false;
    }
    !trimmed
        .chars()
        .any(|c| matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

fn tokenize_format(fmt: &str) -> Vec<FmtPart> {
    let chars: Vec<char> = fmt.chars().collect();
    let mut parts = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == ']') {
                let lit: String = chars[i + 1..i + 1 + rel_end].iter().collect();
                parts.push(FmtPart::Literal(lit));
                i += rel_end + 2;
                continue;
            }
        }
        let rest: String = chars[i..].iter().collect();
        if let Some(&tok) = TOKENS.iter().find(|&&t| rest.starts_with(t)) {
            parts.push(FmtPart::Token(tok));
            i += tok.chars().count();
        } else {
            let ch = chars[i];
            i += 1;
            if let Some(FmtPart::Literal(prev)) = parts.last_mut() {
                prev.push(ch);
            } else {
                parts.push(FmtPart::Literal(ch.to_string()));
            }
        }
    }
    parts
}

/// Format a date+time using Moment-style tokens. UTF-8 safe (`Vec<char>`).
pub fn format_datetime(date: CivilDate, hms: (u32, u32, u32), fmt: &str, first_day: u32) -> String {
    let (iso_y, iso_w) = date.iso_week_date();
    let (loc_y, loc_w) = date.locale_week_date(first_day);
    let (hour, min, sec) = hms;
    let mut out = String::with_capacity(fmt.len() + 8);
    for part in tokenize_format(fmt) {
        match part {
            FmtPart::Literal(s) => out.push_str(&s),
            FmtPart::Token(tok) => match tok {
                "YYYY" => out.push_str(&format!("{:04}", date.year)),
                "YY" => out.push_str(&format!("{:02}", date.year.rem_euclid(100))),
                "GGGG" => out.push_str(&format!("{:04}", iso_y)),
                "GG" => out.push_str(&format!("{:02}", iso_y.rem_euclid(100))),
                "gggg" => out.push_str(&format!("{:04}", loc_y)),
                "gg" => out.push_str(&format!("{:02}", loc_y.rem_euclid(100))),
                "MMMM" => out.push_str(MONTHS_FULL[(date.month - 1) as usize]),
                "MMM" => out.push_str(MONTHS_SHORT[(date.month - 1) as usize]),
                "MM" => out.push_str(&format!("{:02}", date.month)),
                "M" => out.push_str(&date.month.to_string()),
                "DD" => out.push_str(&format!("{:02}", date.day)),
                "D" => out.push_str(&date.day.to_string()),
                "WW" => out.push_str(&format!("{:02}", iso_w)),
                "W" => out.push_str(&iso_w.to_string()),
                "ww" => out.push_str(&format!("{:02}", loc_w)),
                "w" => out.push_str(&loc_w.to_string()),
                "dddd" => out.push_str(DAYS_FULL[date.weekday() as usize]),
                "ddd" => out.push_str(DAYS_SHORT[date.weekday() as usize]),
                "Q" => out.push_str(&date.quarter().to_string()),
                "HH" => out.push_str(&format!("{:02}", hour)),
                "mm" => out.push_str(&format!("{:02}", min)),
                "ss" => out.push_str(&format!("{:02}", sec)),
                _ => out.push_str(tok),
            },
        }
    }
    out
}

pub fn format_date(date: CivilDate, fmt: &str, first_day: u32) -> String {
    format_datetime(date, (0, 0, 0), fmt, first_day)
}

/// Compute `(rel_path, title)` for a periodic note on `date`.
pub fn resolve_rel_path(
    cfg: &PeriodConfig,
    period: Period,
    date: CivilDate,
    first_day: u32,
) -> Result<(String, String), VaultError> {
    let fmt = if is_valid_periodic_format(&cfg.format) {
        cfg.format.trim()
    } else {
        period.default_format()
    };
    let stem = format_date(date, fmt, first_day).trim().to_owned();
    if stem.is_empty() || stem.starts_with('/') || stem.ends_with('/') {
        return Err(VaultError::InvalidPath(
            "invalid formatted periodic note path".into(),
        ));
    }
    let folder = cfg.folder.trim_matches('/');
    let rel_path = if folder.is_empty() {
        format!("{stem}.md")
    } else {
        format!("{folder}/{stem}.md")
    };
    validate_vault_rel_path(&rel_path)?;
    let title = stem.rsplit('/').next().unwrap_or(&stem).to_owned();
    Ok((rel_path, title))
}

#[derive(Debug, Default, Clone, Copy)]
struct ParsedFields {
    year: Option<i32>,
    yy: Option<i32>,
    iso_year: Option<i32>,
    iso_yy: Option<i32>,
    loc_year: Option<i32>,
    loc_yy: Option<i32>,
    month: Option<u32>,
    day: Option<u32>,
    iso_week: Option<u32>,
    loc_week: Option<u32>,
    quarter: Option<u32>,
}

fn match_digits(chars: &[char], idx: usize, min_w: usize, max_w: usize) -> Vec<(usize, u32)> {
    let mut hits = Vec::new();
    for len in (min_w..=max_w).rev() {
        if idx + len <= chars.len() && chars[idx..idx + len].iter().all(|c| c.is_ascii_digit()) {
            let s: String = chars[idx..idx + len].iter().collect();
            if let Ok(v) = s.parse::<u32>() {
                hits.push((idx + len, v));
            }
        }
    }
    hits
}

fn match_parts(
    parts: &[FmtPart],
    pi: usize,
    chars: &[char],
    ci: usize,
    fields: ParsedFields,
) -> Option<ParsedFields> {
    if pi == parts.len() {
        return (ci == chars.len()).then_some(fields);
    }
    match &parts[pi] {
        FmtPart::Literal(lit) => {
            let lchars: Vec<char> = lit.chars().collect();
            if ci + lchars.len() <= chars.len() && chars[ci..ci + lchars.len()] == lchars[..] {
                match_parts(parts, pi + 1, chars, ci + lchars.len(), fields)
            } else {
                None
            }
        }
        FmtPart::Token(tok) => {
            let try_num = |min_w, max_w, apply: fn(&mut ParsedFields, u32)| {
                for (next_ci, val) in match_digits(chars, ci, min_w, max_w) {
                    let mut next = fields;
                    apply(&mut next, val);
                    if let Some(done) = match_parts(parts, pi + 1, chars, next_ci, next) {
                        return Some(done);
                    }
                }
                None
            };
            match *tok {
                "YYYY" => try_num(4, 4, |f, v| f.year = Some(v as i32)),
                "YY" => try_num(2, 2, |f, v| f.yy = Some(v as i32)),
                "GGGG" => try_num(4, 4, |f, v| f.iso_year = Some(v as i32)),
                "GG" => try_num(2, 2, |f, v| f.iso_yy = Some(v as i32)),
                "gggg" => try_num(4, 4, |f, v| f.loc_year = Some(v as i32)),
                "gg" => try_num(2, 2, |f, v| f.loc_yy = Some(v as i32)),
                "MM" => try_num(2, 2, |f, v| f.month = Some(v)),
                "M" => try_num(1, 2, |f, v| f.month = Some(v)),
                "DD" => try_num(2, 2, |f, v| f.day = Some(v)),
                "D" => try_num(1, 2, |f, v| f.day = Some(v)),
                "WW" => try_num(2, 2, |f, v| f.iso_week = Some(v)),
                "W" => try_num(1, 2, |f, v| f.iso_week = Some(v)),
                "ww" => try_num(2, 2, |f, v| f.loc_week = Some(v)),
                "w" => try_num(1, 2, |f, v| f.loc_week = Some(v)),
                "Q" => try_num(1, 1, |f, v| f.quarter = Some(v)),
                "MMMM" | "MMM" => {
                    let list = if *tok == "MMMM" {
                        &MONTHS_FULL
                    } else {
                        &MONTHS_SHORT
                    };
                    let rest: String = chars[ci..].iter().collect();
                    for (idx, name) in list.iter().enumerate() {
                        if rest.starts_with(name) {
                            let mut next = fields;
                            next.month = Some(idx as u32 + 1);
                            if let Some(done) =
                                match_parts(parts, pi + 1, chars, ci + name.chars().count(), next)
                            {
                                return Some(done);
                            }
                        }
                    }
                    None
                }
                "dddd" | "ddd" => {
                    let list = if *tok == "dddd" {
                        &DAYS_FULL
                    } else {
                        &DAYS_SHORT
                    };
                    let rest: String = chars[ci..].iter().collect();
                    for name in list {
                        if rest.starts_with(name) {
                            if let Some(done) =
                                match_parts(parts, pi + 1, chars, ci + name.chars().count(), fields)
                            {
                                return Some(done);
                            }
                        }
                    }
                    None
                }
                _ => None,
            }
        }
    }
}

fn date_from_iso_week(year: i32, week: u32) -> Option<CivilDate> {
    if !(1..=53).contains(&week) {
        return None;
    }
    let jan4 = CivilDate::new(year, 1, 4)?;
    let week1_mon = jan4.add_days(1 - i64::from(jan4.iso_weekday()));
    Some(week1_mon.add_days(i64::from(week - 1) * 7))
}

fn date_from_locale_week(year: i32, week: u32, first_day: u32) -> Option<CivilDate> {
    if first_day == 1 {
        return date_from_iso_week(year, week);
    }
    if !(1..=54).contains(&week) {
        return None;
    }
    let jan1 = CivilDate::new(year, 1, 1)?;
    let jan1_dow = (jan1.weekday() + 7 - (first_day % 7)) % 7;
    let week1_start = jan1.add_days(-i64::from(jan1_dow));
    Some(week1_start.add_days(i64::from(week - 1) * 7))
}

/// Parse a vault-relative `.md` path against a period config and verify exact round-trip.
pub fn parse_periodic_date(
    rel_path: &str,
    cfg: &PeriodConfig,
    period: Period,
    first_day: u32,
) -> Option<CivilDate> {
    let no_ext = rel_path.strip_suffix(".md")?;
    let folder = cfg.folder.trim_matches('/');
    let stem = if folder.is_empty() {
        no_ext
    } else {
        no_ext.strip_prefix(&format!("{folder}/"))?
    };
    let fmt = if is_valid_periodic_format(&cfg.format) {
        cfg.format.trim()
    } else {
        period.default_format()
    };
    let parts = tokenize_format(fmt);
    let chars: Vec<char> = stem.chars().collect();
    let f = match_parts(&parts, 0, &chars, 0, ParsedFields::default())?;
    let year = f.year.or_else(|| f.yy.map(|y| 2000 + y));
    let candidate = match period {
        Period::Daily => CivilDate::new(year?, f.month?, f.day?),
        Period::Weekly => {
            if let (Some(gy), Some(gw)) = (
                f.iso_year.or_else(|| f.iso_yy.map(|y| 2000 + y)),
                f.iso_week,
            ) {
                date_from_iso_week(gy, gw)
            } else if let (Some(ly), Some(lw)) = (
                f.loc_year.or_else(|| f.loc_yy.map(|y| 2000 + y)),
                f.loc_week,
            ) {
                date_from_locale_week(ly, lw, first_day)
            } else {
                None
            }
        }
        Period::Monthly => CivilDate::new(year?, f.month?, 1),
        Period::Quarterly => {
            let q = f.quarter?;
            (1..=4)
                .contains(&q)
                .then(|| CivilDate::new(year?, (q - 1) * 3 + 1, 1))
                .flatten()
        }
    }?;
    (format_date(candidate, fmt, first_day) == stem).then_some(candidate)
}
