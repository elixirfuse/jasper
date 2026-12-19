//! Task conversion: Logseq keyword tasks become checkbox tasks, with
//! priority, scheduled/deadline dates, logbook timestamps, and trailing
//! block anchors folded into the text (port of `tasks.ts`).

use super::codescope::outside_code_spans;
use super::journals::logseq_date_to_iso;
use crate::markdown_output::{next_non_blank_line, outside_markdown_fences};

const KEYWORDS: [&str; 11] = [
    "TODO",
    "DOING",
    "DONE",
    "LATER",
    "NOW",
    "WAITING",
    "WAIT",
    "STARTED",
    "IN-PROGRESS",
    "CANCELLED",
    "CANCELED",
];

/// `(indent, keyword, rest)` of a task line.
fn parse_task_line(line: &str) -> Option<(&str, &str, &str)> {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let indent = &line[..indent_len];
    let rest = &line[indent_len..];
    let rest = rest.strip_prefix("- ")?;
    let keyword_end = rest
        .find(|c: char| c != '-' && !c.is_ascii_uppercase())
        .unwrap_or(rest.len());
    let keyword = &rest[..keyword_end];
    if !KEYWORDS.contains(&keyword) {
        return None;
    }
    let after = &rest[keyword_end..];
    let after = after.strip_prefix(':').unwrap_or(after);
    if after.is_empty() {
        return Some((indent, keyword, ""));
    }
    let after = after.strip_prefix([' ', '\t'])?;
    Some((indent, keyword, after))
}

fn checkbox(state: &str) -> char {
    match state {
        "DONE" => 'x',
        "CANCELLED" | "CANCELED" => '-',
        "DOING" | "NOW" | "STARTED" | "IN-PROGRESS" => '/',
        _ => ' ',
    }
}

#[derive(Debug, Clone, Default)]
struct DateSpec {
    date: String,
    time: Option<String>,
    repeater: Option<String>,
}

fn find_iso(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for i in 0..bytes.len().saturating_sub(9) {
        let window = &bytes[i..i + 10];
        let is_iso = window[4] == b'-'
            && window[7] == b'-'
            && (0..10).all(|k| k == 4 || k == 7 || window[k].is_ascii_digit());
        if is_iso {
            return Some(text[i..i + 10].to_string());
        }
    }
    None
}

fn find_time(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i + 4 < bytes.len() {
        let boundary = i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t';
        if boundary
            && bytes[i].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2] == b':'
            && bytes[i + 3].is_ascii_digit()
            && bytes[i + 4].is_ascii_digit()
        {
            let hh: u32 = text[i..i + 2].parse().unwrap_or(99);
            let mm: u32 = text[i + 3..i + 5].parse().unwrap_or(99);
            if hh <= 23 && mm <= 59 {
                let after = bytes.get(i + 5);
                if after.is_none_or(|c| *c == b' ' || *c == b'\t') {
                    return Some(text[i..i + 5].to_string());
                }
            }
        }
        i += 1;
    }
    None
}

fn find_repeater(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for i in 0..bytes.len() {
        if !matches!(bytes[i], b'.' | b'+') {
            continue;
        }
        let mut j = i;
        let mut markers = 0usize;
        while j < bytes.len() && matches!(bytes[j], b'.' | b'+') && markers < 2 {
            j += 1;
            markers += 1;
        }
        let digits_start = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j == digits_start {
            continue;
        }
        if j < bytes.len() && matches!(bytes[j], b'y' | b'm' | b'w' | b'd' | b'h') {
            return Some(text[i..=j].to_string());
        }
    }
    None
}

fn parse_date_spec(inner: &str) -> Option<DateSpec> {
    let date = find_iso(inner)
        .unwrap_or_else(|| inner.replace("[[", "").replace("]]", "").trim().to_string());
    let date = if find_iso(&date).is_none() {
        logseq_date_to_iso(&date).unwrap_or_default()
    } else {
        date
    };
    if date.is_empty() {
        return None;
    }
    let time = find_time(inner);
    let repeater = find_repeater(inner);
    Some(DateSpec {
        date,
        time,
        repeater,
    })
}

fn extract_date(value: &str) -> String {
    let mut raw = value.trim().to_string();
    if raw.starts_with("#{") && raw.ends_with('}') {
        let inner = &raw[2..raw.len() - 1];
        raw = inner
            .split('"')
            .nth(1)
            .map(|s| s.to_string())
            .unwrap_or_default();
    }
    let clean = raw.replace("[[", "").replace("]]", "").trim().to_string();
    if clean.contains("{{") {
        return String::new();
    }
    find_iso(&clean).unwrap_or_else(|| logseq_date_to_iso(&clean).unwrap_or_default())
}

fn leading_width(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

const UNIT_WORDS: [(char, &str); 5] = [
    ('y', "year"),
    ('m', "month"),
    ('w', "week"),
    ('d', "day"),
    ('h', "hour"),
];

fn repeat_phrase(repeater: &str) -> String {
    let bytes = repeater.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && matches!(bytes[i], b'.' | b'+') {
        i += 1;
    }
    if i == 0 || i > 2 {
        return String::new();
    }
    let digits_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let Ok(count) = repeater[digits_start..i].parse::<u32>() else {
        return String::new();
    };
    let Some(unit) = bytes.get(i).and_then(|c| {
        UNIT_WORDS
            .iter()
            .find(|(ch, _)| *ch as u8 == *c)
            .map(|(_, word)| *word)
    }) else {
        return String::new();
    };
    if count == 1 {
        format!("every {unit}")
    } else {
        format!("every {count} {unit}s")
    }
}

fn date_link(date: &str, time: Option<&str>) -> String {
    if date.is_empty() {
        return String::new();
    }
    match time {
        Some(time) => format!("[[{date}]] {time}"),
        None => format!("[[{date}]]"),
    }
}

fn date_detail(label: &str, spec: &DateSpec) -> String {
    let mut detail = format!("{label} {}", date_link(&spec.date, spec.time.as_deref()));
    if let Some(repeater) = &spec.repeater {
        let phrase = repeat_phrase(repeater);
        if phrase.is_empty() {
            detail.push_str(&format!(" ({repeater})"));
        } else {
            detail.push_str(&format!(" {phrase} ({repeater})"));
        }
    }
    detail
}

fn is_block_anchor_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// `(anchor, rest-without-anchor)` of a trailing `^anchor` on a task
/// line: `(?:^|\s)(\^[A-Za-z0-9_-]+)\s*$`, leftmost match wins.
fn split_trailing_anchor(rest: &str) -> (String, String) {
    let bytes = rest.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] != b'^' {
            continue;
        }
        if i > 0 && bytes[i - 1] != b' ' && bytes[i - 1] != b'\t' {
            continue;
        }
        let mut j = i + 1;
        while j < bytes.len() && is_block_anchor_char(bytes[j] as char) {
            j += 1;
        }
        if j == i + 1 {
            continue;
        }
        if rest[j..].trim_matches([' ', '\t']).is_empty() {
            return (
                rest[i..j].to_string(),
                rest[..i].trim_end_matches([' ', '\t']).to_string(),
            );
        }
    }
    (String::new(), rest.to_string())
}

pub(crate) fn convert_tasks(content: &str, keep_time_tracking: bool) -> String {
    outside_markdown_fences(content, &mut |segment| {
        convert_task_segment(segment, keep_time_tracking)
    })
}

fn convert_task_segment(content: &str, keep_time_tracking: bool) -> String {
    let mut processed = content.to_string();
    if !keep_time_tracking {
        // Drop LOGBOOK..END spans; their clock lines are noise.
        let mut kept: Vec<&str> = Vec::new();
        let mut in_logbook = false;
        for line in content.split('\n') {
            if line.trim_start().starts_with(":LOGBOOK:") {
                in_logbook = true;
                continue;
            }
            if in_logbook && line.contains(":END:") {
                in_logbook = false;
                continue;
            }
            if !in_logbook {
                kept.push(line);
            }
        }
        processed = kept.join("\n");
    }

    let lines: Vec<&str> = processed.split('\n').collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        let Some((indent, state, rest_line)) = parse_task_line(line) else {
            out.push(line.to_string());
            i += 1;
            continue;
        };
        let mut rest: String = rest_line.to_string();

        // Blank separators do not end task metadata; continuation lines
        // are indented past their task.
        let mut continuation: Vec<&str> = Vec::new();
        let mut j = i + 1;
        while j < lines.len() {
            let l = lines[j];
            if l.trim().is_empty() {
                let Some(peek) = next_non_blank_line(&lines, j + 1) else {
                    break;
                };
                let peek_is_task = peek.trim_start().starts_with("- ");
                let peek_width = leading_width(peek);
                if peek_is_task && peek_width <= indent.len() {
                    break;
                }
                if peek_width > indent.len() || !peek_is_task {
                    continuation.push(l);
                    j += 1;
                    continue;
                }
                break;
            }
            if l.trim_start().starts_with("- ") {
                break;
            }
            if leading_width(l) <= indent.len() {
                break;
            }
            continuation.push(l);
            j += 1;
        }

        // `[#A]` priority (`\s*` after the bracket may be empty).
        let mut priority = String::new();
        if rest.starts_with("[#")
            && rest.len() > 3
            && matches!(rest.as_bytes()[2], b'A' | b'B' | b'C')
            && rest.as_bytes()[3] == b']'
        {
            priority = (rest.as_bytes()[2] as char).to_string();
            rest = rest[4..].trim_start_matches([' ', '\t']).to_string();
        }

        // Continuation metadata overrides inline metadata, so inline
        // SCHEDULED/DEADLINE markers come out first.
        let mut scheduled: Option<DateSpec> = None;
        let mut deadline: Option<DateSpec> = None;
        rest = outside_code_spans(&rest, |segment| {
            remove_inline_date_markers(segment, &mut scheduled, &mut deadline)
        });

        let mut kept: Vec<String> = Vec::new();
        let mut created = String::new();
        let mut done = String::new();
        let mut cancelled = String::new();
        let mut in_logbook = false;
        for cl in &continuation {
            let line = cl.to_string();
            if in_logbook {
                if line.contains(":END:") {
                    in_logbook = false;
                }
                kept.push(line);
                continue;
            }
            if line.trim_start().starts_with(":LOGBOOK:") {
                in_logbook = true;
                kept.push(line);
                continue;
            }
            if let Some((marker, inner)) = split_date_marker_line(&line) {
                let inner = inner.strip_suffix('>').unwrap_or(inner);
                if let Some(parsed) = parse_date_spec(inner) {
                    if marker == "SCHEDULED" {
                        scheduled = Some(parsed);
                    } else {
                        deadline = Some(parsed);
                    }
                    continue;
                }
                kept.push(line);
                continue;
            }
            if let Some((name, value)) = parse_task_property_line(&line) {
                if let Some(date) = match name {
                    "created" | "completed" | "done" | "cancelled" | "canceled" => {
                        let date = extract_date(value);
                        if date.is_empty() {
                            None
                        } else {
                            Some(date)
                        }
                    }
                    _ => None,
                } {
                    match name {
                        "created" => created = date,
                        "completed" | "done" => done = date,
                        _ => cancelled = date,
                    }
                    continue;
                }
            }
            if !line.trim().is_empty() {
                kept.push(line);
            }
        }

        let mut details: Vec<String> = Vec::new();
        if !priority.is_empty() {
            details.push(format!("priority {priority}"));
        }
        if let Some(spec) = &scheduled {
            details.push(date_detail("scheduled", spec));
        }
        if let Some(spec) = &deadline {
            details.push(date_detail("due", spec));
        }
        if !created.is_empty() {
            details.push(format!("created {}", date_link(&created, None)));
        }
        if !done.is_empty() {
            details.push(format!("completed {}", date_link(&done, None)));
        }
        if !cancelled.is_empty() {
            details.push(format!("cancelled {}", date_link(&cancelled, None)));
        }

        let (anchor, rest_no_anchor) = split_trailing_anchor(&rest);
        let rest_trimmed = rest_no_anchor.trim().to_string();
        let mut pieces: Vec<&str> = Vec::new();
        if !rest_trimmed.is_empty() {
            pieces.push(&rest_trimmed);
        }
        let joined_details = details.join(", ");
        if !joined_details.is_empty() {
            pieces.push(&joined_details);
        }
        let text = pieces.join(" — ");
        let mut task = if !text.is_empty() {
            format!("{indent}- [{}] {text}", checkbox(state))
        } else {
            format!("{indent}- [{}]", checkbox(state))
        };
        if !anchor.is_empty() {
            task.push(' ');
            task.push_str(&anchor);
        }
        out.push(task);
        out.extend(kept);
        i = j;
    }

    out.join("\n")
}

/// Remove inline `SCHEDULED: <...>` / `DEADLINE: <...>` markers, storing
/// the parsed specs.
fn remove_inline_date_markers(
    segment: &str,
    scheduled: &mut Option<DateSpec>,
    deadline: &mut Option<DateSpec>,
) -> String {
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(segment.len());
    let mut closer = crate::scan::ForwardFind::new(">");
    let mut i = 0usize;
    while i < bytes.len() {
        let boundary = i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t';
        let rest = &segment[i..];
        let keyword = if boundary && rest.starts_with("SCHEDULED:") {
            Some("SCHEDULED")
        } else if boundary && rest.starts_with("DEADLINE:") {
            Some("DEADLINE")
        } else {
            None
        };
        if let Some(keyword) = keyword {
            let mut j = i + keyword.len() + 1; // past ':'
            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
            if bytes.get(j) == Some(&b'<') {
                if let Some(close_abs) = closer.find(segment, j + 1) {
                    let inner = &segment[j + 1..close_abs];
                    if let Some(parsed) = parse_date_spec(inner) {
                        if keyword == "SCHEDULED" {
                            *scheduled = Some(parsed);
                        } else {
                            *deadline = Some(parsed);
                        }
                        // The regex consumed the whitespace before the
                        // keyword; drop what the removal strands.
                        out = out.trim_end_matches([' ', '\t']).to_string();
                        i = close_abs + 1;
                        continue;
                    }
                }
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
}

/// `(MARKER, inner)` of a continuation `SCHEDULED: <...>` line.
fn split_date_marker_line(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    let (marker, rest) = if let Some(rest) = trimmed.strip_prefix("SCHEDULED:") {
        ("SCHEDULED", rest)
    } else {
        ("DEADLINE", trimmed.strip_prefix("DEADLINE:")?)
    };
    let rest = rest.trim_start();
    let inner = rest.strip_prefix('<')?;
    Some((marker, inner))
}

/// `(name, value)` of a `created:: ...`-style continuation property.
fn parse_task_property_line(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    let trimmed = trimmed.strip_prefix('.').unwrap_or(trimmed);
    let (key, value) = super::properties::parse_property_line(trimmed)?;
    match key {
        "created" | "completed" | "done" | "cancelled" | "canceled" => Some((key, value)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_basic_tasks() {
        assert_eq!(
            convert_tasks("- TODO Buy milk\n", false),
            "- [ ] Buy milk\n"
        );
        assert_eq!(convert_tasks("- DONE Ship\n", false), "- [x] Ship\n");
        assert_eq!(convert_tasks("- DOING Half\n", false), "- [/] Half\n");
        assert_eq!(convert_tasks("- NOW Active\n", false), "- [/] Active\n");
        assert_eq!(convert_tasks("- WAITING On x\n", false), "- [ ] On x\n");
        assert_eq!(convert_tasks("- CANCELLED No\n", false), "- [-] No\n");
    }

    #[test]
    fn parses_priority_and_details() {
        let out = convert_tasks(
            "- TODO [#A] Write docs\n  SCHEDULED: <2024-06-15 Sat>\n",
            false,
        );
        assert_eq!(
            out,
            "- [ ] Write docs — priority A, scheduled [[2024-06-15]]\n"
        );
    }

    #[test]
    fn parses_repeaters() {
        let out = convert_tasks("- DOING Review\n  DEADLINE: <2024-06-20 Thu .+1w>\n", false);
        assert_eq!(out, "- [/] Review — due [[2024-06-20]] every week (.+1w)\n");
        let out = convert_tasks("- LATER Low\n  SCHEDULED: <2024-09-01 Sun ++2w>\n", false);
        assert_eq!(
            out,
            "- [ ] Low — scheduled [[2024-09-01]] every 2 weeks (++2w)\n"
        );
    }

    #[test]
    fn drops_logbook_by_default() {
        let out = convert_tasks(
            "- DONE Ship\n  completed:: 2024-06-10\n  :LOGBOOK:\n  CLOCK: a--b => 8:00\n  :END:\n",
            false,
        );
        assert_eq!(out, "- [x] Ship — completed [[2024-06-10]]\n");
        let out = convert_tasks(
            "- DONE Ship\n  completed:: 2024-06-10\n  :LOGBOOK:\n  CLOCK: a--b => 8:00\n  :END:\n",
            true,
        );
        assert!(out.contains(":LOGBOOK:"));
        assert!(out.contains("CLOCK: a--b => 8:00"));
    }

    #[test]
    fn keeps_anchors_on_tasks() {
        let out = convert_tasks("- TODO Call back ^abc123\n", false);
        assert_eq!(out, "- [ ] Call back ^abc123\n");
    }

    #[test]
    fn blank_lines_do_not_end_metadata() {
        let out = convert_tasks(
            "- TODO Task\n  created:: 2024-01-01\n\n  deadline-ish text\n",
            false,
        );
        // Blank continuation lines drop out of the kept lines.
        assert_eq!(
            out,
            "- [ ] Task — created [[2024-01-01]]\n  deadline-ish text\n"
        );
    }
}
