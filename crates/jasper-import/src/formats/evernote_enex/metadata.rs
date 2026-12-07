//! Run settings and note frontmatter for the ENEX importer.
//!
//! [`RunSettings`] reads the `format_options["evernote"]` map (the
//! reference's toggles), and [`frontmatter`] renders a note's metadata —
//! tags, source URL, author, location, reminders, dates — into the JSON
//! map the shared frontmatter serializer emits. The small path and data
//! URL helpers used across the run live here too.

use super::model::EnexNote;
use crate::options::ImportOptions;

/// Per-run settings read from `format_options["evernote"]`. The
/// reference's `useHashTags` toggle is accepted but inert (tags land in
/// frontmatter either way), as is `dateFormat` (dates render as
/// `YYYY-MM-DDTHH:mm:ss`) and `turndownOptions` (the shared converter's
/// ATX headings are fixed).
#[derive(Debug, Clone)]
pub(super) struct RunSettings {
    /// Skip notes clipped by the vendor's web clipper.
    pub(super) skip_webclips: bool,
    /// Tag appended to every v10 task line.
    pub(super) task_tag: String,
    /// Nested-tag mapping: the separator inside the export, its
    /// replacement, and what spaces in tags become.
    pub(super) tag_separator_in_en: String,
    pub(super) tag_replace_separator_with: String,
    pub(super) tag_replace_space_with: String,
}

impl RunSettings {
    pub(super) fn from_options(opts: &ImportOptions) -> Self {
        let map = opts.options_for("evernote");
        let nested: serde_json::Map<String, serde_json::Value> = map
            .get("nestedTags")
            .and_then(|value| value.as_object())
            .cloned()
            .unwrap_or_default();
        let string_key = |key: &str, default: &str| -> String {
            nested
                .get(key)
                .and_then(|v| v.as_str())
                .unwrap_or(default)
                .to_string()
        };
        Self {
            skip_webclips: ImportOptions::bool_option(&map, "skipWebClips", false),
            task_tag: ImportOptions::string_option(&map, "taskTag").unwrap_or_default(),
            tag_separator_in_en: string_key("separatorInEN", "_"),
            tag_replace_separator_with: string_key("replaceSeparatorWith", "/"),
            tag_replace_space_with: string_key("replaceSpaceWith", "-"),
        }
    }
}

/// Frontmatter per the reference mapping: tags, source URL, author,
/// location, reminders, and the note's dates.
pub fn frontmatter(
    note: &EnexNote,
    settings: &RunSettings,
) -> serde_json::Map<String, serde_json::Value> {
    let mut map = serde_json::Map::new();

    let tags: Vec<serde_json::Value> = note
        .tags
        .iter()
        .filter_map(|tag| settings.clean_tag(tag))
        .map(serde_json::Value::String)
        .collect();
    if !tags.is_empty() {
        map.insert("tags".into(), serde_json::Value::Array(tags));
    }
    if !note.source_url.is_empty() {
        map.insert(
            "source".into(),
            serde_json::Value::String(note.source_url.clone()),
        );
    }
    if !note.author.is_empty() {
        map.insert(
            "author".into(),
            serde_json::Value::String(note.author.clone()),
        );
    }
    for (key, raw) in [("latitude", &note.latitude), ("longitude", &note.longitude)] {
        if let Some(raw) = raw {
            let value = match raw.trim().parse::<f64>() {
                Ok(number) => serde_json::Number::from_f64(number)
                    .map(serde_json::Value::Number)
                    .unwrap_or_else(|| serde_json::Value::String(raw.clone())),
                Err(_) => serde_json::Value::String(raw.clone()),
            };
            map.insert(key.into(), value);
        }
    }
    if let Some(ms) = note.created_ms {
        map.insert(
            "created".into(),
            serde_json::Value::String(crate::time::iso8601_from_unix_ms(ms)),
        );
    }
    if let Some(ms) = note.updated_ms {
        map.insert(
            "updated".into(),
            serde_json::Value::String(crate::time::iso8601_from_unix_ms(ms)),
        );
    }
    if let Some(ms) = note.reminder_ms {
        map.insert(
            "reminder".into(),
            serde_json::Value::String(format_datetime_fixed(ms)),
        );
    }
    if let Some(ms) = note.reminder_done_ms {
        map.insert(
            "reminder-done".into(),
            serde_json::Value::String(format_datetime_fixed(ms)),
        );
    }
    map
}

impl RunSettings {
    /// Clean one tag for frontmatter: a leading `#` is dropped, the
    /// export's nested separator becomes the replacement, and spaces take
    /// the space replacement (all per run settings).
    pub(super) fn clean_tag(&self, tag: &str) -> Option<String> {
        let trimmed = tag.trim();
        let mut clean = trimmed.strip_prefix('#').unwrap_or(trimmed).to_string();
        if !self.tag_separator_in_en.is_empty() {
            clean = clean.replace(&self.tag_separator_in_en, &self.tag_replace_separator_with);
        }
        clean = clean.replace(' ', &self.tag_replace_space_with);
        if clean.is_empty() {
            None
        } else {
            Some(clean)
        }
    }
}

/// Join two vault-path segments with a slash (either side may be empty).
pub(super) fn join_path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}

/// Split an enex basename on the `@@@` stack separator: the trailing
/// segment names the notebook, the earlier ones name the folder stack.
/// A basename with no separator is the notebook itself.
pub(super) fn notebook_stack_and_name(basename: &str) -> (Vec<String>, String) {
    let segments: Vec<&str> = basename.split("@@@").collect();
    let Some((last, rest)) = segments.split_last() else {
        return (Vec::new(), basename.to_string());
    };
    let name = if last.is_empty() {
        basename.to_string()
    } else {
        last.to_string()
    };
    (
        rest.iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect(),
        name,
    )
}

/// The next free sibling for a taken note path (`Name 2.md` style),
/// checking in-batch plans, claims, and the vault. The search starts at
/// suffix `start` (every lower suffix is known taken); the second value
/// is the suffix to resume from next time.
pub(super) fn next_free(
    parent: &str,
    desired: &str,
    start: u32,
    taken: &dyn Fn(&str) -> bool,
) -> (String, u32) {
    let file_name = crate::vault::base_name(desired);
    let (stem, ext) = match file_name.rfind('.') {
        Some(idx) if idx > 0 => (&file_name[..idx], &file_name[idx..]),
        _ => (file_name, ""),
    };
    // No fixed ceiling: the old 100_000 cap fell back to `desired`, a path
    // the caller already knew was taken. Callers pass the resume point back
    // in, so the search stays linear overall.
    for n in start.max(1)..u32::MAX {
        let candidate = join_path(parent, &format!("{stem} {n}{ext}"));
        if !taken(&candidate) {
            return (candidate, n + 1);
        }
    }
    // Unreachable in practice (4 billion siblings).
    (
        join_path(parent, &format!("{stem} {}{ext}", u32::MAX)),
        u32::MAX,
    )
}

/// Split a `data:` URL into `(mime, is_base64, payload)`.
pub(super) fn parse_data_url(value: &str) -> Option<(String, bool, &str)> {
    let rest = value.strip_prefix("data:")?;
    let comma = rest.find(',')?;
    let header = &rest[..comma];
    let payload = &rest[comma + 1..];
    let mut parts = header.split(';');
    let mime = parts.next().unwrap_or("").to_string();
    let mut base64 = false;
    for flag in parts {
        if flag.eq_ignore_ascii_case("base64") {
            base64 = true;
        }
    }
    if mime.is_empty() {
        return None;
    }
    Some((mime, base64, payload))
}

/// Minimal percent-decoding for non-base64 data URL payloads.
pub(super) fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 < bytes.len()
                && bytes[i + 1].is_ascii_hexdigit()
                && bytes[i + 2].is_ascii_hexdigit()
            {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            } else {
                // A truncated or malformed escape is corrupt input.
                return None;
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Render epoch ms as `YYYY-MM-DDTHH:mm:ss` (the reference's default date
/// format), in UTC.
fn format_datetime_fixed(ms: i64) -> String {
    let iso = crate::time::iso8601_from_unix_ms(ms);
    iso.trim_end_matches('Z')
        .split('.')
        .next()
        .unwrap_or(&iso)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_urls_split_into_mime_and_payload() {
        assert_eq!(
            parse_data_url("data:image/png;base64,QUJD"),
            Some(("image/png".to_string(), true, "QUJD"))
        );
        assert_eq!(
            parse_data_url("data:text/plain,hello%20world"),
            Some(("text/plain".to_string(), false, "hello%20world"))
        );
        assert_eq!(parse_data_url("http://x.test/a.png"), None);
        assert_eq!(parse_data_url("data:,x"), None);
    }

    #[test]
    fn percent_decoding_is_strict() {
        assert_eq!(
            percent_decode("hello%20world"),
            Some("hello world".to_string())
        );
        assert_eq!(percent_decode("100%"), None);
        assert_eq!(percent_decode("%zz"), None);
    }

    #[test]
    fn fixed_datetime_renders_the_reference_shape() {
        let ms = crate::time::unix_ms_from_iso8601("2024-01-31T12:34:56Z").unwrap();
        assert_eq!(format_datetime_fixed(ms), "2024-01-31T12:34:56");
    }

    #[test]
    fn path_joining_handles_empty_segments() {
        assert_eq!(join_path("", "a.md"), "a.md");
        assert_eq!(join_path("Evernote", "a.md"), "Evernote/a.md");
    }
}
