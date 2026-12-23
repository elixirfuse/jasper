//! Evernote v10 task lists: `<task>` elements rendered into markdown lines
//! and placed where their task-group markers sit in the converted body.
//!
//! The HTML converter turns a `--en-task-group` div into a
//! `<ENEX-EN-V10-TASK>id</ENEX-EN-V10-TASK>` marker line; this pass
//! replaces each marker with its group's task lines (sorted by sort
//! weight). Tasks whose group has no marker in the note go before the
//! body; a marker naming an empty group is removed.

use super::model::EnexTask;
use std::collections::{HashMap, HashSet};

/// Zones at UTC+12 or later (some only in summer), where a local day ends
/// within the same UTC date. A list, because the crate carries no time zone database.
const FAR_EAST_ZONES: &[&str] = &[
    "Antarctica/McMurdo",
    "Asia/Anadyr",
    "Asia/Kamchatka",
    "NZ",
    "NZ-CHAT",
    "Pacific/Apia",
    "Pacific/Auckland",
    "Pacific/Chatham",
    "Pacific/Enderbury",
    "Pacific/Fakaofo",
    "Pacific/Fiji",
    "Pacific/Funafuti",
    "Pacific/Kanton",
    "Pacific/Kiritimati",
    "Pacific/Kwajalein",
    "Pacific/Majuro",
    "Pacific/Nauru",
    "Pacific/Norfolk",
    "Pacific/Tarawa",
    "Pacific/Tongatapu",
    "Pacific/Wake",
    "Pacific/Wallis",
];

/// The due date as the author picked it. An all-day task is due at 23:59:59
/// of the local day, stored in UTC, which west of UTC is already the next
/// date. Twelve hours earlier is the right UTC date for every zone from
/// UTC-12 to UTC+11; a zone past that which the list above lacks (or an
/// export without the zone) would read one day early.
fn due_date(task: &EnexTask) -> Option<String> {
    let mut ms = task.due_ms?;
    if task.due_all_day && !FAR_EAST_ZONES.contains(&task.time_zone.trim()) {
        ms = ms.saturating_sub(12 * 60 * 60 * 1000);
    }
    Some(crate::time::date_from_unix_ms(ms))
}

/// One task line: checkbox, optional tag, title, due and reminder date
/// markers, and a priority icon.
pub fn task_line(task: &EnexTask, task_tag: &str) -> String {
    let status = if task.open { "[ ]" } else { "[x]" };
    let mut line = format!("- {status}");
    if !task_tag.is_empty() {
        line.push(' ');
        line.push_str(task_tag);
    }
    if !task.title.is_empty() {
        line.push(' ');
        line.push_str(&task.title);
    }
    if let Some(date) = due_date(task) {
        line.push_str(&format!(" 📅 {date}"));
    }
    if let Some(ms) = task.reminder_ms {
        line.push_str(&format!(" ⏳ {}", crate::time::date_from_unix_ms(ms)));
    }
    line.push_str(if task.flag { " 🔼" } else { " 🔽" });
    line
}

const MARKER_OPEN: &str = "<ENEX-EN-V10-TASK>";
const MARKER_CLOSE: &str = "</ENEX-EN-V10-TASK>";

/// Upper bound on markers scanned in one note, so a hostile body cannot
/// spin the scan.
const MAX_MARKERS: usize = 10_000;

struct MarkerSpan {
    /// Byte range of the marker including its surrounding newline runs.
    start: usize,
    end: usize,
    /// Byte range of the id between the tags.
    id: (usize, usize),
    /// Newline-run lengths immediately before and after the marker.
    before_newlines: usize,
    after_newlines: usize,
}

impl MarkerSpan {
    fn replacement(&self, lines: Option<Vec<String>>) -> String {
        match lines {
            Some(lines) => format!(
                "{}{}{}",
                "\n".repeat(self.before_newlines),
                lines.join("\n"),
                "\n".repeat(self.after_newlines)
            ),
            None => {
                // An empty group: keep one side's line structure, or drop
                // the marker entirely when it sat at an edge.
                let before = "\n".repeat(self.before_newlines);
                let after = "\n".repeat(self.after_newlines);
                if before.len() > after.len() {
                    before
                } else {
                    after
                }
            }
        }
    }
}

/// Find every task-group marker with its surrounding newline runs.
fn find_markers(markdown: &str) -> Vec<MarkerSpan> {
    let mut markers = Vec::new();
    let mut search_from = 0usize;
    // End of the previous span, its trailing newline run included.
    let mut claimed_to = 0usize;
    while markers.len() < MAX_MARKERS {
        let Some(open_at) = markdown[search_from..]
            .find(MARKER_OPEN)
            .map(|at| at + search_from)
        else {
            break;
        };
        let Some(close_at) = markdown[open_at..]
            .find(MARKER_CLOSE)
            .map(|at| at + open_at)
        else {
            break;
        };
        let id_start = open_at + MARKER_OPEN.len();
        let id_end = close_at;
        let end = close_at + MARKER_CLOSE.len();

        // Count only newlines after the previous marker: two adjacent
        // markers otherwise both claimed the run between them, the second
        // span started before the first ended, and the caller's slice
        // between them panicked.
        let before_newlines = markdown[claimed_to.min(open_at)..open_at]
            .bytes()
            .rev()
            .take_while(|&b| b == b'\n')
            .count();
        let after_newlines = markdown[end..].bytes().take_while(|&b| b == b'\n').count();

        markers.push(MarkerSpan {
            start: open_at - before_newlines,
            end: end + after_newlines,
            id: (id_start, id_end),
            before_newlines,
            after_newlines,
        });
        search_from = end;
        claimed_to = end + after_newlines;
    }
    markers
}

/// Place the tasks into the markdown. `task_tag` (a run option) is
/// appended to every task line when set.
pub fn place_tasks(markdown: &str, tasks: &[EnexTask], task_tag: &str) -> String {
    if tasks.is_empty() && !markdown.contains(MARKER_OPEN) {
        return markdown.to_string();
    }

    let mut sorted: Vec<&EnexTask> = tasks.iter().collect();
    sorted.sort_by(|a, b| compare_weights(&a.sort_weight, &b.sort_weight));

    // Group once, so each marker and each orphan check is a map lookup:
    // filtering every task per marker was O(markers x tasks).
    let mut by_group: HashMap<&str, Vec<&EnexTask>> = HashMap::new();
    for task in &sorted {
        by_group
            .entry(task.group_id.as_str())
            .or_default()
            .push(task);
    }

    let markers = find_markers(markdown);
    let mut placed_ids: HashSet<&str> = HashSet::new();
    let mut out = String::with_capacity(markdown.len());
    let mut cursor = 0usize;

    for marker in &markers {
        let id = &markdown[marker.id.0..marker.id.1];
        let first_use = placed_ids.insert(id);
        let group: Vec<String> = if first_use {
            by_group
                .get(id)
                .into_iter()
                .flatten()
                .map(|task| task_line(task, task_tag))
                .collect()
        } else {
            Vec::new()
        };

        // Copy the untouched text before this marker's newline run.
        out.push_str(&markdown[cursor..marker.start]);
        if group.is_empty() {
            // Marker at the very start or end drops entirely; otherwise
            // one side's newline run survives to separate the neighbors.
            // Right after another marker (whose replacement already ends
            // in the shared newline run) it drops entirely too.
            let follows_marker = cursor != 0 && marker.start == cursor;
            if marker.start != 0 && marker.end != markdown.len() && !follows_marker {
                out.push_str(&marker.replacement(None));
            }
        } else {
            out.push_str(&marker.replacement(Some(group)));
        }
        cursor = marker.end;
    }
    out.push_str(&markdown[cursor..]);

    let orphans: Vec<String> = sorted
        .iter()
        .filter(|task| !placed_ids.contains(task.group_id.as_str()))
        .map(|task| task_line(task, task_tag))
        .collect();
    if orphans.is_empty() {
        return out;
    }
    if out.is_empty() {
        return orphans.join("\n");
    }
    format!("{}\n\n{}", orphans.join("\n"), out)
}

fn compare_weights(a: &str, b: &str) -> std::cmp::Ordering {
    a.cmp(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(title: &str, weight: &str, group: &str) -> EnexTask {
        EnexTask {
            title: title.to_string(),
            open: true,
            flag: false,
            sort_weight: weight.to_string(),
            group_id: group.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn a_task_line_carries_status_dates_and_priority() {
        let open = task("Check paper", "M", "g");
        let line = task_line(&open, "");
        assert_eq!(line, "- [ ] Check paper 🔽");

        let closed = EnexTask {
            open: false,
            flag: true,
            due_ms: crate::time::unix_ms_from_iso8601("2026-10-02T21:59:59Z"),
            reminder_ms: crate::time::unix_ms_from_iso8601("2026-10-01T08:00:00Z"),
            ..task("New version", "M", "g")
        };
        assert_eq!(
            task_line(&closed, ""),
            "- [x] New version 📅 2026-10-02 ⏳ 2026-10-01 🔼"
        );

        // A configured task tag sits right after the checkbox.
        assert_eq!(task_line(&open, "#todo"), "- [ ] #todo Check paper 🔽");
    }

    #[test]
    fn an_all_day_task_is_due_on_the_authors_date() {
        let due = |stamp: &str, all_day: bool, zone: &str| {
            let task = EnexTask {
                due_ms: crate::time::unix_ms_from_iso8601(stamp),
                due_all_day: all_day,
                time_zone: zone.to_string(),
                ..task("t", "M", "g")
            };
            task_line(&task, "")
        };
        // End of 10 March in New York, Berlin (summer) and UTC.
        for stamp in [
            "2024-03-11T03:59:59Z",
            "2024-03-10T21:59:59Z",
            "2024-03-10T23:59:59Z",
        ] {
            assert_eq!(due(stamp, true, ""), "- [ ] t 📅 2024-03-10 🔽", "{stamp}");
        }
        // The same moment is the end of that very day in Auckland.
        assert_eq!(
            due("2024-03-10T10:59:59Z", true, "Pacific/Auckland"),
            "- [ ] t 📅 2024-03-10 🔽"
        );
        // A task with a time keeps the date it was stored under.
        assert_eq!(
            due("2024-03-11T03:59:59Z", false, ""),
            "- [ ] t 📅 2024-03-11 🔽"
        );
    }

    #[test]
    fn tasks_fill_their_group_marker_sorted_by_weight() {
        let md = "Before\n<ENEX-EN-V10-TASK>g1</ENEX-EN-V10-TASK>\nAfter";
        let got = place_tasks(
            md,
            &[
                task("Second of two", "N", "g1"),
                task("Sorted first", "A", "g1"),
                task("First of two", "M", "g1"),
            ],
            "",
        );
        // The replacement keeps the line structure the marker had: a
        // single-newline marker stays tight around the group.
        assert_eq!(
            got,
            "Before\n- [ ] Sorted first 🔽\n- [ ] First of two 🔽\n- [ ] Second of two 🔽\nAfter"
        );
    }

    #[test]
    fn an_empty_group_marker_vanishes_between_neighbors() {
        let md = "Before\n<ENEX-EN-V10-TASK>g1</ENEX-EN-V10-TASK>\nAfter";
        assert_eq!(place_tasks(md, &[], ""), "Before\nAfter");
    }

    #[test]
    fn an_empty_group_marker_at_an_edge_drops_cleanly() {
        let md = "<ENEX-EN-V10-TASK>g1</ENEX-EN-V10-TASK>\nBody";
        assert_eq!(place_tasks(md, &[], ""), "Body");
    }

    #[test]
    fn orphan_tasks_go_before_the_body() {
        let md = "# ToDO\n\n* * *";
        let got = place_tasks(md, &[task("Check paper", "M", "g1")], "");
        assert_eq!(got, "- [ ] Check paper 🔽\n\n# ToDO\n\n* * *");
    }

    #[test]
    fn a_repeated_marker_id_is_empty_the_second_time() {
        let md = "<ENEX-EN-V10-TASK>g1</ENEX-EN-V10-TASK>\nmiddle\n<ENEX-EN-V10-TASK>g1</ENEX-EN-V10-TASK>";
        let got = place_tasks(md, &[task("only", "A", "g1")], "");
        assert_eq!(got, "- [ ] only 🔽\nmiddle");
    }

    #[test]
    fn notes_without_markers_or_tasks_pass_through() {
        assert_eq!(place_tasks("plain body", &[], ""), "plain body");
    }
}
