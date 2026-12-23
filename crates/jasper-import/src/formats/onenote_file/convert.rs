//! Converts page content to markdown (port of `convert.ts`). The writer
//! emits the same markdown the reference does — inline emphasis, tasks,
//! callouts, GFM tables, `$...$` math — writing assets through a
//! caller-supplied callback.

// Page-conversion layer: full OneNote page shape kept for parity.
#![allow(dead_code)]

use super::ink_svg::{strokes_to_svg, SvgStroke};
use super::semantic::content::{
    Element, Image, Ink, ListInfo, Page, Paragraph, Table, Tag, TextRun,
};
use crate::util;

/// Converts half-inch ink units to CSS pixels at 96 DPI.
const PIXELS_PER_INK_UNIT: f64 = 48.0;

/// The reader also leaves out the bytes of an attachment over its size limit.
const NO_DATA_REASON: &str = "the attachment has no data or is too large to import";
const INK_LIMIT_REASON: &str = "some handwriting was left out: the section holds too much of it";

/// One attachment the conversion saved.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedAttachment {
    pub path: String,
    pub name: String,
}

/// Takes the name of what was left out and the reason.
pub(crate) type OnSkipped<'a> = dyn FnMut(&str, &str) + 'a;

/// What a conversion needs from the importer.
pub(crate) struct ConvertOptions<'a> {
    /// Writes one asset and answers with the link target, or `None` to
    /// leave it out.
    pub save_attachment: &'a mut dyn FnMut(&[u8], &str) -> Option<ResolvedAttachment>,
    /// Turns an internal OneNote page title into the note name written by
    /// the importer.
    pub resolve_internal_link: Option<&'a dyn Fn(&str) -> String>,
    /// Called when an asset has no bytes (or none saved), or when
    /// handwriting was left out.
    pub on_skipped: Option<&'a mut OnSkipped<'a>>,
    /// What the note is called, for attachments named after it.
    pub note_name: Option<String>,
    /// Polls cancellation between elements.
    pub is_cancelled: Option<&'a dyn Fn() -> bool>,
}

/// One converted page.
pub(crate) struct ConvertedPage {
    pub markdown: String,
    pub attachments: Vec<ResolvedAttachment>,
}

const INVISIBLE_MATH_RANGE: std::ops::RangeInclusive<u32> = 0x2061..=0x2064;

// Preserve scripts before NFKC folds their glyphs to ordinary characters.
const SUPERSCRIPTS: &[(char, char)] = &[
    ('⁰', '0'),
    ('¹', '1'),
    ('²', '2'),
    ('³', '3'),
    ('⁴', '4'),
    ('⁵', '5'),
    ('⁶', '6'),
    ('⁷', '7'),
    ('⁸', '8'),
    ('⁹', '9'),
    ('⁺', '+'),
    ('⁻', '-'),
    ('⁼', '='),
    ('⁽', '('),
    ('⁾', ')'),
    ('ⁿ', 'n'),
    ('ⁱ', 'i'),
];
const SUBSCRIPTS: &[(char, char)] = &[
    ('₀', '0'),
    ('₁', '1'),
    ('₂', '2'),
    ('₃', '3'),
    ('₄', '4'),
    ('₅', '5'),
    ('₆', '6'),
    ('₇', '7'),
    ('₈', '8'),
    ('₉', '9'),
    ('₊', '+'),
    ('₋', '-'),
    ('₌', '='),
    ('₍', '('),
    ('₎', ')'),
];

fn script_runs(text: &str, glyphs: &[(char, char)], marker: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run: Vec<char> = Vec::new();

    for ch in text.chars() {
        if let Some(&(_, plain)) = glyphs.iter().find(|(glyph, _)| *glyph == ch) {
            run.push(plain);
            continue;
        }
        if !run.is_empty() {
            let decoded: String = run.drain(..).collect();
            out.push_str(marker);
            out.push('{');
            out.push_str(&decoded);
            out.push('}');
        }
        out.push(ch);
    }
    if !run.is_empty() {
        let decoded: String = run.drain(..).collect();
        out.push_str(marker);
        out.push('{');
        out.push_str(&decoded);
        out.push('}');
    }

    out
}

fn to_latex(text: &str) -> String {
    let scripted = script_runs(&script_runs(text, SUPERSCRIPTS, "^"), SUBSCRIPTS, "_");
    let normalized = super::nfkc::nfkc_normalize(&scripted);
    let cleaned: String = normalized
        .chars()
        .filter(|ch| !INVISIBLE_MATH_RANGE.contains(&u32::from(*ch)))
        .collect();
    cleaned.trim().to_string()
}

/// Extracts `Page title` from `onenote:...#Page%20title&section-id=...`.
fn internal_page_title(url: &str) -> Option<String> {
    if !url.to_lowercase().starts_with("onenote:") {
        return None;
    }

    let hash = url.find('#')?;
    let tail = &url[hash + 1..];
    let separator = tail.find('&');
    let encoded = &tail[..separator.unwrap_or(tail.len())];
    if encoded.is_empty() {
        return None;
    }

    Some(decode_uri_component(encoded).unwrap_or_else(|| encoded.to_string()))
}

/// `decodeURIComponent`: rejects invalid percent escapes and invalid
/// UTF-8 rather than guessing.
fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0usize;

    while index < bytes.len() {
        if bytes[index] != b'%' {
            out.push(bytes[index]);
            index += 1;
            continue;
        }
        let high = bytes
            .get(index + 1)
            .and_then(|b| (*b as char).to_digit(16))?;
        let low = bytes
            .get(index + 2)
            .and_then(|b| (*b as char).to_digit(16))?;
        out.push((high * 16 + low) as u8);
        index += 3;
    }

    String::from_utf8(out).ok()
}

/// `encodeURI`: escapes everything the set of URI-legal characters does
/// not cover, as UTF-8 percent escapes.
fn encode_uri(text: &str) -> String {
    const SAFE: &str = "-_.!~*'();/?:@&=+$,#";

    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || SAFE.contains(ch) {
            out.push(ch);
        } else {
            let mut buffer = [0u8; 4];
            for byte in ch.encode_utf8(&mut buffer).as_bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    out
}

/// [`encode_uri`] for a stored URL, which is already encoded where it needs
/// to be: a `%XX` escape is kept, or the link would open another address.
fn encode_external_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    let mut rest = url;
    while let Some(at) = rest.find('%') {
        out.push_str(&encode_uri(&rest[..at]));
        let is_escape = rest.as_bytes()[at + 1..]
            .get(..2)
            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit));
        out.push_str(if is_escape { "%" } else { "%25" });
        rest = &rest[at + 1..];
    }
    out.push_str(&encode_uri(rest));
    out
}

/// Escapes `[`, `]`, backtick, and `<` for inline markdown.
fn escape_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '[' || ch == ']' || ch == '`' || ch == '<' {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Escapes a line so it cannot be read as a block construct.
fn escape_line_start(line: &str) -> String {
    // `^(\s*\d+)([.)])(?=\s)` — a numbered line escapes its period (a
    // backslash before a digit would be shown as is).
    {
        let mut cursor = 0usize;
        let chars: Vec<(usize, char)> = line.char_indices().collect();
        let mut index = 0usize;
        while index < chars.len() && chars[index].1.is_whitespace() {
            cursor = chars[index].0 + chars[index].1.len_utf8();
            index += 1;
        }
        let digits_start = cursor;
        while index < chars.len() && chars[index].1.is_ascii_digit() {
            cursor = chars[index].0 + chars[index].1.len_utf8();
            index += 1;
        }
        if cursor > digits_start {
            if let Some(&(offset, punct)) = chars.get(index) {
                if punct == '.' || punct == ')' {
                    let after = chars.get(index + 1);
                    let followed_by_space = after.is_some_and(|&(_, ch)| ch.is_whitespace());
                    if followed_by_space {
                        return format!(
                            "{}\\{}{}",
                            &line[..offset],
                            punct,
                            &line[offset + punct.len_utf8()..]
                        );
                    }
                }
            }
        }
    }

    // `^(\s*)(...)` — block-construct lookalikes escape their marker.
    let indent_end = line
        .char_indices()
        .find(|&(_, ch)| !ch.is_whitespace())
        .map(|(offset, _)| offset)
        .unwrap_or(line.len());
    let indent = &line[..indent_end];
    let rest = &line[indent_end..];

    let marker: Option<String> = (|| {
        let mut chars = rest.chars().peekable();
        match chars.next() {
            Some('#') => {
                let mut hashes = 1;
                while hashes < 6 && chars.peek() == Some(&'#') {
                    chars.next();
                    hashes += 1;
                }
                let consumed = hashes;
                let after = rest[consumed..].chars().next();
                if after.is_none_or(|ch| ch.is_whitespace()) {
                    return Some("#".repeat(consumed));
                }
                None
            }
            Some('>') => Some(">".to_string()),
            Some('|') => Some("|".to_string()),
            Some('-') => {
                let after = rest[1..].chars().next();
                if after.is_some_and(|ch| ch.is_whitespace()) {
                    return Some("-".to_string());
                }
                if rest.chars().all(|ch| ch == '-') && rest.chars().count() >= 3 {
                    return Some("-".repeat(rest.chars().count()));
                }
                None
            }
            Some('*') | Some('+') => {
                let after = rest[1..].chars().next();
                if after.is_some_and(|ch| ch.is_whitespace()) {
                    return Some(rest.chars().next().unwrap().to_string());
                }
                None
            }
            Some('`') => {
                let count = rest.chars().take_while(|&ch| ch == '`').count();
                if count >= 3 {
                    return Some("`".repeat(count));
                }
                None
            }
            Some('~') => {
                let count = rest.chars().take_while(|&ch| ch == '~').count();
                if count >= 3 {
                    return Some("~".repeat(count));
                }
                None
            }
            Some('=') => {
                if rest.chars().all(|ch| ch == '=') && rest.chars().count() >= 3 {
                    return Some("=".repeat(rest.chars().count()));
                }
                None
            }
            _ => None,
        }
    })();

    match marker {
        Some(marker) => format!("{indent}\\{marker}{}", &rest[marker.len()..]),
        None => line.to_string(),
    }
}

fn render_run(run: &TextRun, options: &mut ConvertOptions<'_>) -> String {
    let text = &run.text;
    if text.is_empty() {
        return String::new();
    }

    let leading_end = text
        .char_indices()
        .find(|&(_, ch)| !ch.is_whitespace())
        .map(|(offset, _)| offset)
        .unwrap_or(text.len());
    let leading = &text[..leading_end];
    let trailing = if text.len() > leading.len() {
        let trailing_start = text
            .char_indices()
            .rev()
            .find(|&(_, ch)| !ch.is_whitespace())
            .map(|(offset, ch)| offset + ch.len_utf8())
            .unwrap_or(text.len());
        &text[trailing_start..]
    } else {
        ""
    };
    let mut core = text[leading.len()..text.len() - trailing.len()].to_string();

    if !core.is_empty() {
        // Formatting around math would end up inside its delimiters.
        if run.math {
            let latex = to_latex(&core);
            if latex.is_empty() {
                return String::new();
            }
            return format!("{leading}${latex}${trailing}");
        }

        core = escape_inline(&core);

        if let Some(highlight) = &run.highlight {
            core = highlighted(&core, highlight);
        }
        if run.superscript {
            core = format!("<sup>{core}</sup>");
        }
        if run.subscript {
            core = format!("<sub>{core}</sub>");
        }
        if run.underline {
            core = format!("<u>{core}</u>");
        }
        if run.bold {
            core = format!("**{core}**");
        }
        if run.italic {
            core = format!("*{core}*");
        }
        if run.strikethrough {
            core = format!("~~{core}~~");
        }
        if let Some(url) = &run.hyperlink_url {
            let page_title = internal_page_title(url);
            let target = match page_title {
                Some(title) => encode_uri(&match options.resolve_internal_link {
                    Some(resolve) => resolve(&title),
                    None => title,
                }),
                None => encode_external_url(url),
            };
            core = format!("[{core}]({target})");
        }
    }

    format!("{leading}{core}{trailing}")
}

fn render_runs(runs: &[TextRun], options: &mut ConvertOptions<'_>) -> String {
    let joined: String = runs
        .iter()
        .map(|run| render_run(run, options))
        .collect::<Vec<_>>()
        .join("");
    // `replace(/\r\n?/g, '\n')` then trim. OneNote stores a Shift+Enter
    // line break as a vertical tab.
    let mut normalized = String::with_capacity(joined.len());
    let mut chars = joined.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            normalized.push('\n');
        } else if ch == '\u{b}' {
            normalized.push('\n');
        } else {
            normalized.push(ch);
        }
    }
    normalized.trim().to_string()
}

#[allow(clippy::type_complexity)] // marker table reads clearer inline
const HIGHLIGHT_MARKERS: &[(&str, &[(u8, u8, u8)])] = &[
    ("🔴", &[(0xff, 0x00, 0x00), (0xff, 0x69, 0xb4)]),
    ("🟠", &[(0xff, 0xa5, 0x00)]),
    ("🟡", &[(0xff, 0xff, 0x00)]),
    ("🟢", &[(0x00, 0xff, 0x00), (0x00, 0x80, 0x00)]),
    ("🔵", &[(0x00, 0x00, 0xff), (0x00, 0xff, 0xff)]),
    ("🟣", &[(0x80, 0x00, 0x80), (0xff, 0x00, 0xff)]),
];

fn highlighted(text: &str, color: &str) -> String {
    let Some((red, green, blue)) = parse_hex_color(color) else {
        return format!("=={text}==");
    };

    let mut nearest = HIGHLIGHT_MARKERS[0].0;
    let mut best = f64::INFINITY;

    for (marker, inks) in HIGHLIGHT_MARKERS {
        for &(ink_red, ink_green, ink_blue) in *inks {
            let distance = (f64::from(ink_red) - f64::from(red)).powi(2)
                + (f64::from(ink_green) - f64::from(green)).powi(2)
                + (f64::from(ink_blue) - f64::from(blue)).powi(2);
            if distance < best {
                best = distance;
                nearest = marker;
            }
        }
    }

    format!("=={nearest}{text}==")
}

fn parse_hex_color(color: &str) -> Option<(u8, u8, u8)> {
    let hex = color.strip_prefix('#')?;
    if hex.len() != 6 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    let red = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let green = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let blue = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((red, green, blue))
}

fn heading_prefix(style_id: Option<&str>) -> String {
    let Some(style_id) = style_id else {
        return String::new();
    };
    let level = style_id.strip_prefix(['h', 'H']).and_then(|rest| {
        let mut chars = rest.chars();
        match (chars.next(), chars.next()) {
            (Some(d), None) if d.is_ascii_digit() && d != '0' => d.to_digit(10),
            _ => None,
        }
    });
    match level {
        Some(level) if (1..=6).contains(&level) => {
            format!("{} ", "#".repeat(level as usize))
        }
        _ => String::new(),
    }
}

/// Deepest list indent written. The level is an untrusted u32 straight
/// from the file; unclamped, `u32::MAX` becomes a 4 GiB run of tabs per
/// line. Real OneNote nesting stays far below this.
const MAX_LIST_DEPTH: usize = 32;

fn list_depth(list: &ListInfo) -> usize {
    (list.level as usize).min(MAX_LIST_DEPTH)
}

fn list_prefix(list: Option<&ListInfo>) -> String {
    let Some(list) = list else {
        return String::new();
    };
    format!(
        "{}{}",
        "\t".repeat(list_depth(list)),
        if list.ordered { "1. " } else { "- " }
    )
}

fn task_prefix(tags: Option<&[Tag]>, list: Option<&ListInfo>) -> Option<String> {
    let task = tags?.iter().find(|tag| tag.checkable)?;
    Some(format!(
        "{}{}",
        "\t".repeat(list.map(list_depth).unwrap_or(0)),
        if task.completed { "- [x] " } else { "- [ ] " }
    ))
}

// NoteTagShape values that represent admonitions. Labels are localized.
fn callout_for(tags: Option<&[Tag]>) -> Option<(&'static str, Option<&str>)> {
    const CALLOUT_SHAPES: &[(u32, &str)] = &[
        (13, "important"), // Yellow star
        (15, "question"),  // Question mark
        (17, "danger"),    // High priority (red exclamation mark)
        (21, "tip"),       // Light bulb
        (111, "question"), // Question balloon
    ];

    for tag in tags? {
        if tag.checkable {
            continue;
        }
        let Some(shape) = tag.shape else {
            continue;
        };
        if let Some((_, callout_type)) = CALLOUT_SHAPES.iter().find(|(value, _)| *value == shape) {
            return Some((callout_type, tag.label.as_deref()));
        }
    }

    None
}

struct Block {
    text: String,
    list_item: bool,
    callout: Option<String>,
}

fn contains_table(elements: &[Element]) -> bool {
    elements.iter().any(|element| match element {
        Element::Table(_) => true,
        Element::Outline(outline) => contains_table(&outline.children),
        Element::Paragraph(paragraph) => contains_table(&paragraph.children),
        _ => false,
    })
}

/// An attachment without an extension is one the vault cannot open.
fn with_extension(base: String, extension: Option<&str>) -> String {
    let Some(extension) = extension else {
        return base;
    };
    if util::extension_from_name(&base).is_some() {
        return base;
    }
    if extension.starts_with('.') {
        format!("{base}{extension}")
    } else {
        format!("{base}.{extension}")
    }
}

struct PageWriter<'a, 'b> {
    options: &'a mut ConvertOptions<'b>,
    page_title: String,
    blocks: Vec<Block>,
    ink_strokes: Vec<SvgStroke>,
    recognized_text: Vec<String>,
    ink_truncated: bool,
    attachments: Vec<ResolvedAttachment>,
}

impl<'a, 'b> PageWriter<'a, 'b> {
    fn new(options: &'a mut ConvertOptions<'b>, page_title: String) -> Self {
        Self {
            options,
            page_title,
            blocks: Vec::new(),
            ink_strokes: Vec::new(),
            recognized_text: Vec::new(),
            ink_truncated: false,
            attachments: Vec::new(),
        }
    }

    fn markdown(&self) -> String {
        let mut lines: Vec<&str> = Vec::new();

        for (index, block) in self.blocks.iter().enumerate() {
            if index > 0 {
                let previous = &self.blocks[index - 1];
                if !(block.list_item && previous.list_item) {
                    lines.push("");
                }
            }
            lines.push(&block.text);
        }

        collapse_blank_lines(&lines.join("\n")).trim().to_string()
    }

    fn push(&mut self, text: String, list_item: bool) {
        self.blocks.push(Block {
            text,
            list_item,
            callout: None,
        });
    }

    fn push_callout(&mut self, callout: (&str, Option<&str>), body: &str) {
        let quoted = body
            .split('\n')
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let title = callout
            .1
            .map(|title| format!(" {}", title))
            .unwrap_or_default();
        let opening = format!("> [!{}]{}", callout.0, title);

        if let Some(previous) = self.blocks.last_mut() {
            if previous.callout.as_deref() == Some(&opening) {
                previous.text.push_str(&format!("\n>\n{quoted}"));
                return;
            }
        }

        self.blocks.push(Block {
            text: format!("{opening}\n{quoted}"),
            list_item: false,
            callout: Some(opening),
        });
    }

    fn write_elements(&mut self, elements: &[Element]) {
        for element in elements {
            if self.options.is_cancelled.is_some_and(|check| check()) {
                return;
            }
            self.write_element(element);
        }
    }

    fn write_element(&mut self, element: &Element) {
        match element {
            Element::Outline(outline) => self.write_elements(&outline.children),
            Element::Paragraph(paragraph) => self.write_paragraph(paragraph),
            Element::Table(table) => self.write_table(table),
            Element::Image(image) => {
                let name = self.image_name(image);
                let data = image.data.clone();
                self.write_asset(data.as_deref(), &name, "", true);
            }
            Element::EmbeddedFile(embedded) => {
                let name = with_extension(
                    embedded
                        .file_name
                        .clone()
                        .unwrap_or_else(|| "attachment".to_string()),
                    embedded.extension.as_deref(),
                );
                let data = embedded.data.clone();
                self.write_asset(data.as_deref(), &name, &name, false);
            }
            Element::Ink(ink) => self.collect_ink(ink),
        }
    }

    fn write_paragraph(&mut self, paragraph: &Paragraph) {
        let text = render_runs(&paragraph.runs, self.options);

        if !text.is_empty() {
            let task = task_prefix(paragraph.tags.as_deref(), paragraph.list.as_ref());
            let prefix = task
                .clone()
                .unwrap_or_else(|| list_prefix(paragraph.list.as_ref()));
            let indent = "\t".repeat(paragraph.list.as_ref().map(list_depth).unwrap_or(0));

            let escaped: Vec<String> = text.split('\n').map(escape_line_start).collect();
            let heading = heading_prefix(paragraph.style_id.as_deref());
            let body = if !prefix.is_empty() {
                format!("{prefix}{}", escaped.join(&format!("  \n{indent}")))
            } else {
                format!("{heading}{}", escaped.join(&format!("  \n{indent}")))
            };
            let callout = callout_for(paragraph.tags.as_deref());

            if let Some(callout) = callout {
                if paragraph.list.is_none() && task.is_none() {
                    self.push_callout(callout, &body);
                } else {
                    let list_item = task.is_some() || paragraph.list.is_some();
                    self.push(body, list_item);
                }
            } else {
                let list_item = task.is_some() || paragraph.list.is_some();
                self.push(body, list_item);
            }
        }

        self.write_elements(&paragraph.children);
    }

    fn write_table(&mut self, table: &Table) {
        if table.rows.is_empty() {
            return;
        }

        // Markdown tables cannot nest, and a table that holds one is layout.
        if table
            .rows
            .iter()
            .any(|row| row.cells.iter().any(|cell| contains_table(&cell.children)))
        {
            for row in &table.rows {
                for cell in &row.cells {
                    self.write_elements(&cell.children);
                }
            }
            return;
        }

        let columns = table
            .rows
            .iter()
            .map(|row| row.cells.len())
            .max()
            .unwrap_or(0);

        let real_cells: usize = table.rows.iter().map(|r| r.cells.len()).sum();
        let missing_cells: usize = table.rows.iter().map(|r| columns - r.cells.len()).sum();
        let pad_rows = missing_cells <= real_cells.saturating_mul(8).saturating_add(4_096);

        let mut rendered: Vec<Vec<String>> = Vec::new();
        for row in &table.rows {
            let row_width = if pad_rows {
                columns
            } else {
                row.cells.len().max(1)
            };
            let mut cells: Vec<String> = Vec::with_capacity(row_width);
            for index in 0..row_width {
                let text = match row.cells.get(index) {
                    Some(cell) => self.render_cell(&cell.children),
                    None => String::new(),
                };
                let flattened: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
                cells.push(flattened.replace('|', "\\|").trim().to_string());
            }
            rendered.push(cells);
        }

        // GFM has no table without a header, so the first row becomes one.
        let mut lines: Vec<String> = Vec::new();
        lines.push(format!("| {} |", rendered[0].join(" | ")));
        lines.push(format!("| {} |", vec!["---"; columns].join(" | ")));
        for row in rendered.iter().skip(1) {
            lines.push(format!("| {} |", row.join(" | ")));
        }

        self.push(lines.join("\n"), false);
    }

    fn collect_ink(&mut self, ink: &Ink) {
        self.ink_truncated |= ink.truncated;
        for stroke in &ink.strokes {
            self.ink_strokes.push(SvgStroke {
                points: stroke
                    .points
                    .iter()
                    .map(|&(x, y)| (x * PIXELS_PER_INK_UNIT, y * PIXELS_PER_INK_UNIT))
                    .collect(),
                color: stroke.color.clone(),
                width: (stroke.width * PIXELS_PER_INK_UNIT).max(1.0),
                opacity: stroke.opacity,
            });
        }

        // Recognition text is repeated on every stroke in a word.
        if let Some(text) = &ink.recognized_text {
            if self.recognized_text.last().map(|last| last == text) != Some(true) {
                self.recognized_text.push(text.clone());
            }
        }
    }

    fn write_collected_ink(&mut self) {
        let name = format!("{} - Ink.svg", self.page_title);
        if self.ink_truncated {
            if let Some(on_skipped) = self.options.on_skipped.as_mut() {
                on_skipped(&name, INK_LIMIT_REASON);
            }
        }
        let Some(svg) = strokes_to_svg(&self.ink_strokes) else {
            return;
        };

        let recognized_text = self.recognized_text.join(" ");
        self.write_asset(Some(svg.as_bytes()), &name, "", true);

        if !recognized_text.is_empty() {
            self.push(recognized_text, false);
        }
    }

    fn image_name(&self, image: &Image) -> String {
        let extension = image.extension.clone().or_else(|| {
            image
                .file_name
                .as_deref()
                .and_then(util::extension_from_name)
                .map(str::to_string)
        });
        with_extension(format!("{} image", self.page_title), extension.as_deref())
    }

    fn write_asset(&mut self, data: Option<&[u8]>, name: &str, label: &str, embed: bool) {
        if let Some(link) = self.render_asset(data, name, label, embed) {
            self.push(link, false);
        }
    }

    fn render_asset(
        &mut self,
        data: Option<&[u8]>,
        name: &str,
        label: &str,
        embed: bool,
    ) -> Option<String> {
        let has_bytes = data.is_some_and(|data| !data.is_empty());
        if !has_bytes {
            if let Some(on_skipped) = self.options.on_skipped.as_mut() {
                on_skipped(name, NO_DATA_REASON);
            }
            return None;
        }
        let data = data.unwrap_or(&[]);

        let attachment = (self.options.save_attachment)(data, name);
        let Some(attachment) = attachment else {
            if let Some(on_skipped) = self.options.on_skipped.as_mut() {
                on_skipped(name, NO_DATA_REASON);
            }
            return None;
        };

        self.attachments.push(attachment.clone());
        let target = encode_uri(&attachment.path);
        Some(if embed {
            format!("![{label}]({target})")
        } else {
            format!("[{label}]({target})")
        })
    }

    fn render_cell(&mut self, children: &[Element]) -> String {
        let mut parts: Vec<String> = Vec::new();

        for child in children {
            match child {
                Element::Paragraph(paragraph) => {
                    parts.push(render_runs(&paragraph.runs, self.options));
                    parts.push(self.render_cell(&paragraph.children));
                }
                Element::Outline(outline) => {
                    parts.push(self.render_cell(&outline.children));
                }
                Element::Image(image) => {
                    let name = self.image_name(image);
                    let data = image.data.clone();
                    if let Some(link) = self.render_asset(data.as_deref(), &name, "", true) {
                        parts.push(link);
                    } else {
                        parts.push(String::new());
                    }
                }
                Element::EmbeddedFile(embedded) => {
                    let name = with_extension(
                        embedded
                            .file_name
                            .clone()
                            .unwrap_or_else(|| "attachment".to_string()),
                        embedded.extension.as_deref(),
                    );
                    let data = embedded.data.clone();
                    if let Some(link) = self.render_asset(data.as_deref(), &name, &name, false) {
                        parts.push(link);
                    } else {
                        parts.push(String::new());
                    }
                }
                Element::Ink(ink) => self.collect_ink(ink),
                Element::Table(_) => {}
            }
        }

        parts
            .iter()
            .filter(|part| !part.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// `replace(/\n{3,}/g, '\n\n')`.
fn collapse_blank_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut newline_run = 0usize;
    for ch in text.chars() {
        if ch == '\n' {
            newline_run += 1;
            if newline_run <= 2 {
                out.push('\n');
            }
        } else {
            newline_run = 0;
            out.push(ch);
        }
    }
    out
}

/// Converts one page to markdown, writing assets as they appear.
pub(crate) fn convert_page(page: &Page, options: &mut ConvertOptions<'_>) -> ConvertedPage {
    let page_title = options
        .note_name
        .clone()
        .unwrap_or_else(|| page.title.clone());
    let mut writer = PageWriter::new(options, page_title);

    let outlines: Vec<Element> = page
        .outlines
        .iter()
        .map(|outline| Element::Outline(outline.clone()))
        .collect();
    writer.write_elements(&outlines);
    let direct = page.direct_content.clone();
    writer.write_elements(&direct);
    writer.write_collected_ink();

    ConvertedPage {
        markdown: writer.markdown(),
        attachments: writer.attachments,
    }
}
