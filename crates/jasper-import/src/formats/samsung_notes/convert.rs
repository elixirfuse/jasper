//! Converts a parsed Samsung Notes note to markdown (port of the
//! reference `samsung-notes/convert.ts`).
//!
//! All text offsets count UTF-16 code units, matching
//! [`super::parse::SamsungText`].

use std::collections::HashMap;

use crate::markdown_output::{escape_inline, escape_line_start, fence_for};

use super::parse::{
    is_js_space, js_trim, SamsungObject, SamsungParagraphFormat, SamsungText, SPAN_BOLD,
    SPAN_HIGHLIGHT, SPAN_ITALIC, SPAN_LINK, SPAN_STRIKETHROUGH, SPAN_UNDERLINE,
};

/// What markdown embeds each media bind ID / drawing, or `None` to leave
/// it out (the reference's `embedImage` / `embedDrawing` callbacks).
pub struct ConvertOptions<'a> {
    pub embed_image: &'a dyn Fn(u32) -> Option<String>,
    pub embed_drawing: &'a dyn Fn(usize) -> Option<String>,
}

/// Paragraph style values Samsung Notes stores for its three heading
/// sizes; body text is 3.
const HEADING_STYLES: [u32; 3] = [0, 1, 2];

/// Bullet types that number their items: digits, circled digits, letters,
/// and roman numerals.
const NUMBERED_BULLETS: [u32; 4] = [4, 5, 6, 7];
const CHECKBOX_BULLET: u32 = 2;
/// Deeper than any list Samsung Notes makes; a damaged file could
/// otherwise ask for millions of tabs.
const MAX_INDENT: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    Text,
    List,
    Block,
    Blank,
}

#[derive(Debug, Clone)]
struct Line {
    kind: LineKind,
    text: String,
}

/// The note's typed text, then the drawing on each page that has one.
pub fn convert_samsung_note(note: &super::parse::SamsungNote, options: &ConvertOptions) -> String {
    let mut lines = match &note.body {
        Some(body) => render_text(body, options),
        None => Vec::new(),
    };
    for index in 0..note.drawings.len() {
        if let Some(embed) = (options.embed_drawing)(index) {
            lines.push(Line {
                kind: LineKind::Block,
                text: embed,
            });
        }
    }
    if note.body.is_none() && lines.is_empty() {
        return String::new();
    }
    let joined = join_lines(&lines);
    // `replace(/^\n+/, '').replace(/\s+$/, '') + '\n'`
    let stripped = joined.trim_start_matches('\n');
    format!("{}\n", stripped.trim_end_matches(is_js_space))
}

fn render_text(source: &SamsungText, options: &ConvertOptions) -> Vec<Line> {
    let styles = Styles::new(source);
    let mut objects: HashMap<usize, &SamsungObject> = HashMap::new();
    for object in &source.objects {
        objects.insert(object.offset(), object);
    }
    let objects = &objects;
    let mut lines: Vec<Line> = Vec::new();
    let line_slices = split_on_newline(&source.text);
    let formats = compute_paragraph_formats(&source.paragraphs, line_slices.len());

    let mut start = 0usize;
    for (index, line_units) in line_slices.into_iter().enumerate() {
        let end = start + line_units.len();
        let format = formats[index];

        let mut on_line: Vec<&SamsungObject> = Vec::new();
        for at in start..end {
            if let Some(object) = objects.get(&at) {
                on_line.push(*object);
            }
        }
        let blocks: Vec<&SamsungObject> = on_line
            .iter()
            .copied()
            .filter(|object| !matches!(object, SamsungObject::Image { .. }))
            .collect();
        let line_string = String::from_utf16_lossy(line_units);
        let without_objects: String = line_string
            .chars()
            .filter(|c| *c != super::parse::OBJECT_CHARACTER)
            .collect();
        let only_objects = line_string.contains(super::parse::OBJECT_CHARACTER)
            && js_trim(&without_objects).is_empty();

        if only_objects && (!blocks.is_empty() || format.bullet.is_none()) {
            for object in &on_line {
                lines.extend(render_object(object, options));
            }
        } else if js_trim(&line_string).is_empty() {
            lines.push(Line {
                kind: LineKind::Blank,
                text: String::new(),
            });
        } else {
            let heading = format.style.is_some_and(|s| HEADING_STYLES.contains(&s));
            let text = styles
                .render(start, end, objects, options, heading)
                .trim_end_matches(is_js_space)
                .to_string();
            if !text.is_empty() {
                let escaped = if only_objects {
                    text
                } else {
                    escape_line_start(&text)
                };
                lines.push(prefix_line(&escaped, &format, heading));
            }
            for object in &blocks {
                lines.extend(render_object(object, options));
            }
        }

        start = end + 1;
    }

    lines
}

#[derive(Debug, Clone, Copy, Default)]
struct ParagraphFormat {
    indent: u32,
    bullet: Option<u32>,
    number: u32,
    style: Option<u32>,
}

/// Resolve paragraph formats for every line in one bounded pass (a later
/// record overrides an earlier one).
fn compute_paragraph_formats(
    records: &[SamsungParagraphFormat],
    line_count: usize,
) -> Vec<ParagraphFormat> {
    let mut formats = vec![
        ParagraphFormat {
            indent: 0,
            bullet: None,
            number: 1,
            style: None,
        };
        line_count
    ];
    let mut budget = MAX_STYLE_UNIT_WRITES;
    for record in records {
        let start = (record.start as usize).min(line_count);
        let end_raw = (record.end as u64).max(record.start as u64 + 1);
        let end = end_raw.min(line_count as u64) as usize;
        if end <= start {
            continue;
        }
        let cost = end - start;
        if cost > budget {
            break;
        }
        budget -= cost;
        for format in &mut formats[start..end] {
            if record.record_type == super::parse::PARAGRAPH_INDENT {
                format.indent = record.first;
            } else if record.record_type == super::parse::PARAGRAPH_BULLET {
                format.bullet = if record.first != 0 {
                    Some(record.first)
                } else {
                    None
                };
                format.number = if record.second != 0 { record.second } else { 1 };
            } else if record.record_type == super::parse::PARAGRAPH_STYLE {
                format.style = Some(record.first);
            }
        }
    }
    formats
}

fn prefix_line(text: &str, format: &ParagraphFormat, heading: bool) -> Line {
    if heading {
        let hashes = "#".repeat(format.style.unwrap_or(0).min(5) as usize + 1);
        return Line {
            kind: LineKind::Text,
            text: format!("{hashes} {text}"),
        };
    }

    let Some(bullet) = format.bullet else {
        return Line {
            kind: LineKind::Text,
            text: text.to_string(),
        };
    };

    let indent = "\t".repeat(format.indent.min(MAX_INDENT) as usize);
    if bullet == CHECKBOX_BULLET {
        return Line {
            kind: LineKind::List,
            text: format!("{indent}- [ ] {text}"),
        };
    }
    if NUMBERED_BULLETS.contains(&bullet) {
        return Line {
            kind: LineKind::List,
            text: format!("{indent}{}. {text}", format.number),
        };
    }
    Line {
        kind: LineKind::List,
        text: format!("{indent}- {text}"),
    }
}

fn render_object(object: &SamsungObject, options: &ConvertOptions) -> Vec<Line> {
    match object {
        SamsungObject::Image { bind_id, .. } => match (options.embed_image)(*bind_id) {
            Some(embed) => vec![Line {
                kind: LineKind::Text,
                text: embed,
            }],
            None => Vec::new(),
        },
        SamsungObject::Code { language, code, .. } => {
            let body: Vec<&str> = code.split('\n').collect();
            let fence = fence_for(&body);
            let language = language
                .to_lowercase()
                .split(is_js_space)
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("-");
            let trimmed_code = code.trim_end_matches('\n');
            vec![Line {
                kind: LineKind::Block,
                text: format!("{fence}{language}\n{trimmed_code}\n{fence}"),
            }]
        }
        SamsungObject::Table { rows, .. } => vec![Line {
            kind: LineKind::Block,
            text: render_table(rows, options),
        }],
        SamsungObject::Other { .. } => Vec::new(),
    }
}

fn render_table(rows: &[Vec<SamsungText>], options: &ConvertOptions) -> String {
    let cell = |source: &SamsungText| -> String {
        let styles = Styles::new(source);
        let mut objects: HashMap<usize, &SamsungObject> = HashMap::new();
        for object in &source.objects {
            objects.insert(object.offset(), object);
        }
        let objects = &objects;
        let mut lines: Vec<String> = Vec::new();
        let mut start = 0usize;
        for line_units in split_on_newline(&source.text) {
            lines.push(styles.render(start, start + line_units.len(), objects, options, false));
            start += line_units.len() + 1;
        }
        // A backslash before a pipe must be escaped too, or it would
        // escape the pipe's own escape.
        let joined = lines.join("<br>");
        let stripped = strip_br_runs(&joined);
        js_trim(&escape_cell_pipes(stripped)).to_string()
    };

    let rendered: Vec<String> = rows
        .iter()
        .map(|row| {
            let cells: Vec<String> = row.iter().map(&cell).collect();
            format!("| {} |", cells.join(" | "))
        })
        .collect();
    let Some(header) = rendered.first() else {
        return String::new();
    };
    let separator = format!(
        "|{}|",
        rows[0]
            .iter()
            .map(|_| " --- ")
            .collect::<Vec<_>>()
            .join("|")
    );
    let mut out = vec![header.clone(), separator];
    out.extend(rendered.into_iter().skip(1));
    out.join("\n")
}

fn strip_br_runs(text: &str) -> &str {
    let mut out = text;
    while let Some(rest) = out.strip_prefix("<br>") {
        out = rest;
    }
    while let Some(rest) = out.strip_suffix("<br>") {
        out = rest;
    }
    out
}

/// `replace(/(\\*)\|/g, (_, slashes) => slashes + slashes + '\\|')`:
/// double the backslashes run before each pipe, then escape the pipe.
fn escape_cell_pipes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            let mut slashes = 0usize;
            while i + slashes < bytes.len() && bytes[i + slashes] == b'\\' {
                slashes += 1;
            }
            if i + slashes < bytes.len() && bytes[i + slashes] == b'|' {
                for _ in 0..slashes * 2 {
                    out.push('\\');
                }
                out.push_str("\\|");
                i += slashes + 1;
                continue;
            }
            for _ in 0..slashes {
                out.push('\\');
            }
            i += slashes;
            continue;
        }
        let ch = text[i..].chars().next().expect("char boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// A blank line keeps tables and code blocks apart from the text around
/// them, and keeps a paragraph after a list from joining its last item.
fn join_lines(lines: &[Line]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut previous = LineKind::Blank;

    for line in lines {
        let separate = line.kind != LineKind::Blank
            && previous != LineKind::Blank
            && (line.kind == LineKind::Block
                || previous == LineKind::Block
                || (previous == LineKind::List && line.kind == LineKind::Text));
        if separate {
            out.push(String::new());
        }
        out.push(line.text.clone());
        previous = line.kind;
    }

    out.join("\n")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Marker {
    Link,
    Highlight,
    Strikethrough,
    Bold,
    Italic,
    Underline,
}

/// Outermost first.
const MARKER_ORDER: [Marker; 6] = [
    Marker::Link,
    Marker::Highlight,
    Marker::Strikethrough,
    Marker::Bold,
    Marker::Italic,
    Marker::Underline,
];

impl Marker {
    fn bit(self) -> u8 {
        1 << MARKER_ORDER.iter().position(|m| *m == self).unwrap_or(0)
    }

    fn open(self, html: bool) -> &'static str {
        match (self, html) {
            (Marker::Link, _) => "[",
            (Marker::Highlight, false) => "==",
            (Marker::Highlight, true) => "<mark>",
            (Marker::Strikethrough, false) => "~~",
            (Marker::Strikethrough, true) => "<s>",
            (Marker::Bold, false) => "**",
            (Marker::Bold, true) => "<b>",
            (Marker::Italic, false) => "*",
            (Marker::Italic, true) => "<i>",
            (Marker::Underline, _) => "<u>",
        }
    }

    fn close(self, html: bool) -> String {
        match (self, html) {
            (Marker::Link, _) => String::new(),
            (Marker::Highlight, false) => "==".into(),
            (Marker::Highlight, true) => "</mark>".into(),
            (Marker::Strikethrough, false) => "~~".into(),
            (Marker::Strikethrough, true) => "</s>".into(),
            (Marker::Bold, false) => "**".into(),
            (Marker::Bold, true) => "</b>".into(),
            (Marker::Italic, false) => "*".into(),
            (Marker::Italic, true) => "</i>".into(),
            (Marker::Underline, _) => "</u>".into(),
        }
    }
}

#[derive(Debug, Clone)]
struct OpenMarker {
    marker: Marker,
    /// Index into the styles' URL table for links.
    url: Option<u16>,
    html: bool,
}

/// Most text units all spans of one text may restyle in total.
const MAX_STYLE_UNIT_WRITES: usize = 64 * 1024 * 1024;

/// Character styles, where the last span to cover a character decides it.
struct Styles<'a> {
    source: &'a SamsungText,
    flags: Vec<u8>,
    links: Vec<Option<u16>>,
    urls: Vec<String>,
}

impl<'a> Styles<'a> {
    fn new(source: &'a SamsungText) -> Self {
        let length = source.text.len();
        let mut flags = vec![0u8; length];
        let mut links: Vec<Option<u16>> = vec![None; length];
        let mut urls: Vec<String> = Vec::new();
        let mut url_index: HashMap<&str, u16> = HashMap::new();
        // Span count and ranges come from the file: n spans each covering
        // the whole text is O(n * len) unit writes, hours for a 10 MiB
        // record. Real notes stay far below this; past it, spans are dropped.
        let mut budget = MAX_STYLE_UNIT_WRITES;

        for span in &source.spans {
            let start = (span.start as usize).min(length);
            let end = (span.end as usize).min(length);
            let cost = end.saturating_sub(start);
            if cost > budget {
                break;
            }
            budget -= cost;
            if span.span_type == SPAN_LINK {
                if let Some(url) = &span.url {
                    // Indices are u16: a 65537th distinct URL used to wrap
                    // to 0 and link to the first URL. Leave it unlinked.
                    let idx = match url_index.get(url.as_str()) {
                        Some(&idx) => idx,
                        None => {
                            let Ok(idx) = u16::try_from(urls.len()) else {
                                continue;
                            };
                            urls.push(url.clone());
                            url_index.insert(url.as_str(), idx);
                            idx
                        }
                    };
                    for link in links.iter_mut().take(end).skip(start) {
                        *link = Some(idx);
                    }
                }
                continue;
            }

            let marker = span_marker(span.span_type);
            let Some(marker) = marker else {
                continue;
            };
            let bit = marker.bit();
            let on = if span.span_type == SPAN_HIGHLIGHT {
                (span.value as u32) >> 24 != 0
            } else {
                span.value != 0
            };
            for flag in flags.iter_mut().take(end).skip(start) {
                if on {
                    *flag |= bit;
                } else {
                    *flag &= !bit;
                }
            }
        }

        Self {
            source,
            flags,
            links,
            urls,
        }
    }

    fn render(
        &self,
        start: usize,
        end: usize,
        objects: &HashMap<usize, &SamsungObject>,
        options: &ConvertOptions,
        heading: bool,
    ) -> String {
        let units = &self.source.text;
        let bold_bit = Marker::Bold.bit();
        let mut open: Vec<OpenMarker> = Vec::new();
        let mut out = String::new();

        let mut at = start;
        while at < end {
            let mut next = at + 1;
            let flags_here = if heading {
                self.flags[at] & !bold_bit
            } else {
                self.flags[at]
            };
            let url = self.links[at];
            while next < end
                && self.flags[next] == self.flags[at]
                && self.links[next] == url
                && units[next] != super::parse::OBJECT_CHARACTER as u16
                && units[at] != super::parse::OBJECT_CHARACTER as u16
            {
                next += 1;
            }

            let run_is_object =
                next - at == 1 && units[at] == super::parse::OBJECT_CHARACTER as u16;
            let run = if run_is_object {
                match objects.get(&at) {
                    Some(object @ SamsungObject::Image { .. }) => render_object(object, options)
                        .iter()
                        .map(|line| line.text.clone())
                        .collect(),
                    _ => String::new(),
                }
            } else {
                escape_inline(&self.source.slice_string(at, next))
            };

            if !js_trim(&run).is_empty() {
                let wanted: Vec<Marker> = MARKER_ORDER
                    .iter()
                    .copied()
                    .filter(|marker| match marker {
                        Marker::Link => url.is_some(),
                        _ => flags_here & marker.bit() != 0,
                    })
                    .collect();
                let keep = open.iter().position(|entry| {
                    !wanted.contains(&entry.marker)
                        || (entry.marker == Marker::Link && entry.url != url)
                });
                let before = out.len();
                if let Some(keep) = keep {
                    close_markers(&mut out, &mut open, &self.urls, keep);
                }
                // Markdown can't close one emphasis and open another inside
                // a word: a marker opened right after a close mid-word is
                // written as HTML instead.
                let mid_word = out.len() > before
                    && at > start
                    // Only the last character before `at` matters; decoding
                    // the whole prefix per run was quadratic in the line.
                    // Two units cover a surrogate pair.
                    && !is_js_space(
                        self.source
                            .slice_string(at.saturating_sub(2).max(start), at)
                            .chars()
                            .next_back()
                            .unwrap_or(' '),
                    )
                    && run.chars().next().is_some_and(|c| !is_js_space(c));

                let leading: String = run.chars().take_while(|c| is_js_space(*c)).collect();
                out.push_str(&leading);
                let rest = &run[leading.len()..];
                for marker in wanted {
                    if open.iter().any(|entry| entry.marker == marker) {
                        continue;
                    }
                    let html = mid_word && marker != Marker::Link;
                    open.push(OpenMarker {
                        marker,
                        url: if marker == Marker::Link { url } else { None },
                        html,
                    });
                    out.push_str(marker.open(html));
                }
                out.push_str(rest);
            } else {
                out.push_str(&run);
            }

            at = next;
        }

        close_markers(&mut out, &mut open, &self.urls, 0);
        out
    }
}

fn span_marker(span_type: u32) -> Option<Marker> {
    match span_type {
        SPAN_BOLD => Some(Marker::Bold),
        SPAN_ITALIC => Some(Marker::Italic),
        SPAN_UNDERLINE => Some(Marker::Underline),
        SPAN_STRIKETHROUGH => Some(Marker::Strikethrough),
        SPAN_HIGHLIGHT => Some(Marker::Highlight),
        _ => None,
    }
}

/// `close(count)` in the reference: pop markers past `count`, appending
/// their closers (link markers close as `](url)`), keeping the run of
/// trailing whitespace where it was.
fn close_markers(out: &mut String, open: &mut Vec<OpenMarker>, urls: &[String], count: usize) {
    let trailing_start = out
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_js_space(*c))
        .map(|(i, _)| i)
        // The start of the run is the last index walking backwards; `next`
        // kept only one space outside the closer (`**bold **`, which is not
        // emphasis in markdown).
        .last()
        .unwrap_or(out.len());
    let trailing = out[trailing_start..].to_string();
    out.truncate(trailing_start);
    while open.len() > count {
        let entry = open.pop().expect("checked length");
        if entry.marker == Marker::Link {
            let url = entry
                .url
                .and_then(|idx| urls.get(idx as usize))
                .map(|url| link_target(url))
                .unwrap_or_default();
            out.push_str(&format!("]({url})"));
        } else {
            out.push_str(&entry.marker.close(entry.html));
        }
    }
    out.push_str(&trailing);
}

fn link_target(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for c in url.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            _ => out.push(c),
        }
    }
    out
}

fn split_on_newline(units: &[u16]) -> Vec<&[u16]> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    for (idx, unit) in units.iter().enumerate() {
        if *unit == b'\n' as u16 {
            lines.push(&units[start..idx]);
            start = idx + 1;
        }
    }
    lines.push(&units[start..]);
    lines
}
