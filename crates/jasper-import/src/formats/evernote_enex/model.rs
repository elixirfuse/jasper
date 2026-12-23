//! ENEX note models extracted from the XML element tree.
//!
//! One captured `<note>` element becomes an [`EnexNote`]: title, dates,
//! cleaned tags, note attributes (location, source URL, author, reminders),
//! the XHTML content blob, resources, and the v10 task elements exported
//! alongside the note body.

use super::xml::Element;
use crate::mime::extension_for_mime;
use crate::time;

/// One `<resource>`: base64 payload plus the metadata used to name it.
#[derive(Debug, Clone, Default)]
pub struct EnexResource {
    /// Raw text of `<data>` (base64, often line-wrapped).
    pub data_text: String,
    pub mime: String,
    /// `<resource-attributes><file-name>` as written by the exporter.
    pub file_name_attr: Option<String>,
    /// `<resource-attributes><timestamp>` in ENEX date form.
    pub timestamp_text: Option<String>,
    /// Text of `<recognition>`; may carry the 32-hex hash media elements
    /// reference instead of the byte digest.
    pub recognition_text: String,
}

/// One `<task>` (Evernote v10 task list entries).
#[derive(Debug, Clone, Default)]
pub struct EnexTask {
    pub title: String,
    /// `open` renders as an unchecked box; anything else counts closed.
    pub open: bool,
    /// Task flag: true renders the medium-priority marker.
    pub flag: bool,
    pub sort_weight: String,
    pub group_id: String,
    pub due_ms: Option<i64>,
    /// The due date is a whole day (`date_only`), not a moment.
    pub due_all_day: bool,
    /// IANA name of the zone the task was made in.
    pub time_zone: String,
    pub reminder_ms: Option<i64>,
}

/// One `<note>`: everything the conversion needs.
#[derive(Debug, Clone, Default)]
pub struct EnexNote {
    pub title: String,
    pub created_ms: Option<i64>,
    pub updated_ms: Option<i64>,
    pub tags: Vec<String>,
    pub latitude: Option<String>,
    pub longitude: Option<String>,
    pub source_url: String,
    pub author: String,
    pub reminder_ms: Option<i64>,
    pub reminder_done_ms: Option<i64>,
    /// Web Clipper notes can be excluded per run settings.
    pub is_webclip: bool,
    /// The XHTML content blob (`<content>` CDATA), all segments joined.
    pub content: String,
    pub resources: Vec<EnexResource>,
    /// `<task>` elements exported inside this note, document order.
    pub tasks: Vec<EnexTask>,
}

/// Extract a note from a captured `<note>` element. Malformed pieces
/// (unreadable dates, missing attributes) degrade to "absent", matching
/// the reference's tolerant reading; structural failures return `Err`.
pub fn note_from_element(element: &Element) -> Result<EnexNote, String> {
    if element.name != "note" {
        return Err(format!("not a note element: {}", element.name));
    }
    let mut note = EnexNote {
        title: element.child_text("title").unwrap_or_default(),
        created_ms: element
            .child_text("created")
            .as_deref()
            .and_then(parse_datetime),
        updated_ms: element
            .child_text("updated")
            .as_deref()
            .and_then(parse_datetime),
        ..Default::default()
    };

    for tag in element.children_named("tag") {
        let tag = tag.text.trim();
        if !tag.is_empty() {
            note.tags.push(tag.to_string());
        }
    }

    // Content may be split across CDATA segments; join them.
    let mut content = String::new();
    for segment in element.children_named("content") {
        content.push_str(&segment.text);
    }
    note.content = content;

    if let Some(attributes) = element.child("note-attributes") {
        note.latitude = attributes.child_text("latitude");
        note.longitude = attributes.child_text("longitude");
        note.source_url = attributes.child_text("source-url").unwrap_or_default();
        note.author = attributes.child_text("author").unwrap_or_default();
        note.reminder_ms = attributes
            .child_text("reminder-time")
            .as_deref()
            .and_then(parse_datetime);
        note.reminder_done_ms = attributes
            .child_text("reminder-done-time")
            .as_deref()
            .and_then(parse_datetime);
        let source_application = attributes
            .child_text("source-application")
            .unwrap_or_default();
        let source = attributes.child_text("source").unwrap_or_default();
        note.is_webclip = source_application == "webclipper.evernote" || source == "web.clip7";
    }

    for resource in element.children_named("resource") {
        // `<data encoding="base64">` is the export shape; a different or
        // absent encoding falls back to raw text bytes.
        let encoding = resource
            .child("data")
            .and_then(|data| data.attr("encoding"))
            .unwrap_or("base64")
            .to_ascii_lowercase();
        let data = resource
            .child("data")
            .map(|data| data.text.clone())
            .unwrap_or_default();
        let data = if encoding == "base64" {
            data
        } else {
            String::new()
        };
        let mut parsed = EnexResource {
            data_text: data,
            mime: resource.child_text("mime").unwrap_or_default(),
            file_name_attr: resource
                .child("resource-attributes")
                .and_then(|attrs| attrs.child_text("file-name")),
            timestamp_text: resource
                .child("resource-attributes")
                .and_then(|attrs| attrs.child_text("timestamp")),
            recognition_text: resource
                .child("recognition")
                .map(|recognition| recognition.text.clone())
                .unwrap_or_default(),
        };
        // Whitespace inside a recognition blob would break the hash scan.
        parsed.recognition_text = parsed
            .recognition_text
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        note.resources.push(parsed);
    }

    for task in element.descendants_named("task") {
        let reminder = task
            .child("reminder")
            .and_then(|r| r.child_text("reminderdate"));
        note.tasks.push(EnexTask {
            title: task.child_text("title").unwrap_or_default(),
            open: task.child_text("taskstatus").as_deref() == Some("open"),
            flag: task.child_text("taskflag").as_deref() == Some("true"),
            sort_weight: task.child_text("sortweight").unwrap_or_default(),
            group_id: task.child_text("taskgroupnotelevelid").unwrap_or_default(),
            due_ms: task
                .child_text("duedate")
                .as_deref()
                .and_then(parse_datetime),
            due_all_day: task.child_text("duedateuioption").as_deref() == Some("date_only"),
            time_zone: task.child_text("timezone").unwrap_or_default(),
            reminder_ms: reminder.as_deref().and_then(parse_datetime),
        });
    }

    Ok(note)
}

/// Parse an ENEX timestamp. Evernote writes compact `YYYYMMDDThhmmssZ`
/// (optionally with a numeric offset); ISO 8601 shapes are accepted too,
/// because some exporters write long-form dates.
pub fn parse_datetime(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let bytes = text.as_bytes();
    if bytes.len() >= 15
        && bytes[..8].iter().all(|b| b.is_ascii_digit())
        && bytes[8] == b'T'
        && bytes[9..15].iter().all(|b| b.is_ascii_digit())
    {
        let reshaped = format!(
            "{}-{}-{}T{}:{}:{}{}",
            &text[0..4],
            &text[4..6],
            &text[6..8],
            &text[9..11],
            &text[11..13],
            &text[13..15],
            &text[15..],
        );
        if let Some(ms) = time::unix_ms_from_iso8601(&reshaped) {
            return Some(ms);
        }
    }
    time::unix_ms_from_iso8601(text)
}

/// The file name a resource lands under (port of the reference's
/// resource-naming rules): the exporter's `file-name` when usable, with
/// Web Clipper query strings dropped, hostile punctuation replaced, and a
/// MIME-derived fallback otherwise.
pub fn resource_file_name(resource: &EnexResource) -> String {
    let mime_fallback = {
        let ext = extension_for_mime(&resource.mime);
        if ext.is_empty() {
            "dat".to_string()
        } else {
            ext.to_string()
        }
    };
    let Some(raw) = resource.file_name_attr.as_deref().filter(|s| !s.is_empty()) else {
        return format!("unknown_filename.{mime_fallback}");
    };

    let segment = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    if let Some((stem, ext)) = split_plain_extension(segment) {
        return format!("{}.{}", replace_hostile(&stem), ext);
    }
    // Web Clipper names can keep the image URL's query, as in
    // photo.png?width=120: retry after stripping a trailing ?/# fragment.
    if let Some(stripped) = strip_query(segment) {
        if let Some((stem, ext)) = split_plain_extension(&stripped) {
            return format!("{}.{}", replace_hostile(&stem), ext);
        }
    }
    format!("{}.{mime_fallback}", replace_hostile(segment.trim_end()))
}

/// `(stem, extension)` when the extension is a plain word (`[a-z0-9]+`,
/// any case) after the final dot; `None` otherwise.
fn split_plain_extension(name: &str) -> Option<(String, String)> {
    let dot = name.rfind('.')?;
    if dot == 0 {
        return None;
    }
    let ext = &name[dot + 1..];
    if ext.is_empty() || !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some((name[..dot].to_string(), ext.to_string()))
}

/// Drop a trailing `?query` / `#fragment` after a plausible extension.
fn strip_query(name: &str) -> Option<String> {
    let cut = name.find(['?', '#'])?;
    let stripped = &name[..cut];
    // Only treat it as a stripped query when what remains ends in a
    // short plain word after a dot (photo.png?x -> photo.png).
    if stripped.rfind('.').is_some() {
        Some(stripped.to_string())
    } else {
        None
    }
}

/// Characters that break vault paths or links become dashes. `#` is
/// deliberately kept: names carry it into the vault intact.
fn replace_hostile(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '/' | '\\' | '?' | '%' | '*' | ':' | '|' | '"' | '<' | '>' | '[' | ']' | '+' => '-',
            _ => c,
        })
        .collect()
}

/// A 32-character lowercase hex run inside a recognition blob, if any.
pub fn recognition_hash(recognition: &str) -> Option<String> {
    const HEX_LEN: usize = 32;
    let bytes = recognition.as_bytes();
    if bytes.len() < HEX_LEN {
        return None;
    }
    let mut run_start = None;
    for (i, b) in bytes.iter().enumerate() {
        if b.is_ascii_hexdigit() && !b.is_ascii_uppercase() {
            if run_start.is_none() {
                run_start = Some(i);
            }
            if i - run_start.unwrap_or(i) + 1 == HEX_LEN {
                return Some(recognition[i + 1 - HEX_LEN..=i].to_string());
            }
        } else {
            run_start = None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::evernote_enex::xml::parse_wanted;

    fn note(input: &str) -> EnexNote {
        let elements = parse_wanted(input, &["note"]).expect("parse");
        note_from_element(&elements[0]).expect("note")
    }

    #[test]
    fn extracts_a_full_note() {
        let got = note(
            r#"<note><title> My note </title>
            <created>20190417T200740Z</created>
            <updated>20190422T193800Z</updated>
            <tag>work</tag><tag> #project_x </tag>
            <note-attributes>
              <latitude>47.62</latitude><longitude>19.13</longitude>
              <author>example</author>
              <source-url>http://example.test/</source-url>
              <source>desktop.mac</source>
            </note-attributes>
            <content><![CDATA[<en-note><div>body</div></en-note>]]></content>
            </note>"#,
        );
        assert_eq!(got.title, "My note");
        assert_eq!(
            got.created_ms,
            time::unix_ms_from_iso8601("2019-04-17T20:07:40Z")
        );
        assert_eq!(
            got.updated_ms,
            time::unix_ms_from_iso8601("2019-04-22T19:38:00Z")
        );
        assert_eq!(got.tags, vec!["work".to_string(), "#project_x".to_string()]);
        assert_eq!(got.latitude.as_deref(), Some("47.62"));
        assert_eq!(got.source_url, "http://example.test/");
        assert_eq!(got.author, "example");
        assert!(!got.is_webclip);
        assert!(got.content.contains("<div>body</div>"));
    }

    #[test]
    fn never_edited_note_was_last_changed_when_created() {
        let got = note("<note><created>20190417T200740Z</created></note>");
        assert_eq!(got.updated_ms, None);
        // The run combines them: mtime falls back to ctime.
        assert_eq!(got.updated_ms.or(got.created_ms), got.created_ms);
    }

    #[test]
    fn an_unreadable_date_is_no_date_at_all() {
        let got =
            note("<note><created>20190417T200740Z</created><updated>not a date</updated></note>");
        assert!(got.created_ms.is_some());
        assert_eq!(got.updated_ms, None);
    }

    #[test]
    fn webclips_are_recognized() {
        assert!(note(
            "<note><note-attributes><source-application>webclipper.evernote</source-application></note-attributes></note>"
        )
        .is_webclip);
        assert!(
            note("<note><note-attributes><source>web.clip7</source></note-attributes></note>")
                .is_webclip
        );
        assert!(
            !note("<note><note-attributes><source>mail.clip</source></note-attributes></note>")
                .is_webclip
        );
    }

    #[test]
    fn resource_names_follow_the_reference_rules() {
        let named = |file_name: &str, mime: &str| {
            resource_file_name(&EnexResource {
                file_name_attr: Some(file_name.to_string()),
                mime: mime.to_string(),
                ..Default::default()
            })
        };
        // A Web Clipper query after the extension is dropped.
        assert_eq!(
            named("/23e4a5a4.png?width=120&height=80&fit=crop", "image/png"),
            "23e4a5a4.png"
        );
        assert_eq!(named("photo.JPG#top", "image/jpeg"), "photo.JPG");
        // An extension that is not a plain word stays in the name.
        assert_eq!(named("scan.final:v2", "image/png"), "scan.final-v2.png");
        // A dot in a folder name is not an extension.
        assert_eq!(named("v1.2/notes", "image/png"), "notes.png");
        // A plain extension is kept even when the MIME type differs.
        assert_eq!(
            named("test.file.with.many.dots.txt", "text/plain"),
            "test.file.with.many.dots.txt"
        );
        assert_eq!(named("What now?.pdf", "application/pdf"), "What now-.pdf");
        assert_eq!(
            named("report.v2#final.pdf", "application/pdf"),
            "report.v2#final.pdf"
        );
        // A resource without a name is named after its MIME type.
        assert_eq!(
            resource_file_name(&EnexResource {
                mime: "image/png".to_string(),
                ..Default::default()
            }),
            "unknown_filename.png"
        );
        assert_eq!(
            resource_file_name(&EnexResource {
                mime: "application/x-unknown".to_string(),
                ..Default::default()
            }),
            "unknown_filename.dat"
        );
    }

    #[test]
    fn tasks_carry_status_flag_and_dates() {
        let got = note(
            r#"<note><title>t</title>
            <task><title>Check paper</title><taskStatus>open</taskStatus>
            <taskFlag>false</taskFlag><sortWeight>M</sortWeight>
            <taskGroupNoteLevelID>g1</taskGroupNoteLevelID>
            <dueDate>20261002T215959Z</dueDate>
            <dueDateUIOption>date_only</dueDateUIOption>
            <timeZone>Europe/Amsterdam</timeZone>
            <reminder><reminderdate>20261001T080000Z</reminderdate></reminder>
            </task>
            <task><title>Done one</title><taskStatus>closed</taskStatus>
            <taskFlag>true</taskFlag><sortWeight>N</sortWeight>
            <taskGroupNoteLevelID>g1</taskGroupNoteLevelID></task>
            </note>"#,
        );
        assert_eq!(got.tasks.len(), 2);
        assert!(got.tasks[0].open);
        assert!(!got.tasks[0].flag);
        assert_eq!(got.tasks[0].group_id, "g1");
        assert_eq!(
            got.tasks[0].due_ms,
            time::unix_ms_from_iso8601("2026-10-02T21:59:59Z")
        );
        assert!(got.tasks[0].due_all_day);
        assert_eq!(got.tasks[0].time_zone, "Europe/Amsterdam");
        assert!(!got.tasks[1].due_all_day);
        assert!(got.tasks[0].reminder_ms.is_some());
        assert!(!got.tasks[1].open);
        assert!(got.tasks[1].flag);
    }

    #[test]
    fn recognition_hash_is_a_32_char_lowercase_hex_run() {
        assert_eq!(
            recognition_hash("办公 <OFRExtraction><hash>0abc1234def56789abc1234def56789a</hash>")
                .as_deref(),
            Some("0abc1234def56789abc1234def56789a")
        );
        assert_eq!(recognition_hash("short abc123"), None);
        assert_eq!(recognition_hash(""), None);
        // Uppercase hex is not what media elements carry; no match.
        assert_eq!(recognition_hash(&"A".repeat(32)), None);
    }

    #[test]
    fn compact_and_iso_dates_both_parse() {
        assert_eq!(
            parse_datetime("20240101T000000Z"),
            time::unix_ms_from_iso8601("2024-01-01T00:00:00Z")
        );
        assert_eq!(
            parse_datetime("2024-01-01T00:00:00Z"),
            time::unix_ms_from_iso8601("2024-01-01T00:00:00Z")
        );
        assert_eq!(parse_datetime("garbage"), None);
        assert_eq!(parse_datetime("   "), None);
    }
}
