//! The Tomboy `.note` conversion (port of the reference `tomboy/core.ts`).
//!
//! A note is a `<note>` document with a `<title>`, a `<text>` holding a
//! `<note-content>` subtree of formatting elements (`bold`, `italic`,
//! `strikethrough`, `highlight`, `monospace`, `size:huge`/`size:large`,
//! `list`/`list-item`, `link:internal`), plus `create-date`,
//! `last-change-date`, and `tags`. The conversion flattens the
//! note-content tree into lines of path-tagged sections, then emits
//! markdown: headings from huge/large/bold lines, `- ` lists (todo-aware
//! checkboxes when the enclosing heading reads as a todo list),
//! `[[wikilinks]]` from internal links, and a frontmatter block with
//! created/changed stamps and notebook tags.

use super::xml::{XmlError, XmlEvent, XmlParser};
use crate::time;
use crate::util;
use std::borrow::Cow;
use std::rc::Rc;

/// How titles survive into the body: always, never, or only when
/// sanitization for the file name would lose characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeepTitleMode {
    /// Always keep the title as an H1.
    Yes,
    /// Never keep the title in the body.
    No,
    /// Keep it only when the file name loses information.
    #[default]
    Automatic,
}

/// Converter settings (the reference's `todoEnabled` / `keepTitleMode`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TomboySettings {
    /// Turn todo-style lists into task checkboxes when a heading (or the
    /// note title) reads as a todo list.
    pub todo_enabled: bool,
    /// Whether the note title stays in the body as an H1.
    pub keep_title: KeepTitleMode,
}

impl Default for TomboySettings {
    fn default() -> Self {
        Self {
            todo_enabled: true,
            keep_title: KeepTitleMode::Automatic,
        }
    }
}

/// One run of text and the XML path it came from (`list/list-item/bold`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentSection {
    pub text: String,
    /// Shared by every run of one element: an owned copy per run let a
    /// deep path times many short lines allocate hundreds of times the
    /// input size.
    pub xml_path: Rc<str>,
}

/// One output line: the sections that produce it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContentLine {
    pub sections: Vec<ContentSection>,
}

/// A parsed Tomboy note.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TomboyNote {
    pub title: String,
    pub content: Vec<ContentLine>,
    pub tags: Vec<String>,
    /// Unix epoch milliseconds, when the note carried a create date.
    pub created_ms: Option<i64>,
    /// Unix epoch milliseconds, when the note carried a change date.
    pub changed_ms: Option<i64>,
}

/// A node of the parsed note-content subtree.
#[derive(Debug, Clone)]
enum ContentNode {
    Text(String),
    Element {
        name: String,
        children: Vec<ContentNode>,
    },
}

/// Hard cap on note-content nesting; the conversion only ever reads a
/// handful of levels, and a deeper document is treated as malformed.
const MAX_CONTENT_DEPTH: usize = 64;

/// Parse a `.note` document into a [`TomboyNote`]. Malformed XML is an
/// error, never a panic or a hang: parsing is bounded by the pull parser's
/// budgets and this walk's depth cap.
pub fn parse_tomboy_note(xml_content: &str) -> Result<TomboyNote, XmlError> {
    let mut walker = DocumentWalker::new();
    let mut parser = XmlParser::new(xml_content);
    while let Some(event) = parser.next_event()? {
        match event {
            XmlEvent::Start { name, self_closing } => walker.on_start(&name, self_closing)?,
            XmlEvent::End { name } => walker.on_end(&name),
            XmlEvent::Text(text) => walker.on_text(&text),
        }
    }

    // A document cut off inside `<tags>` keeps what it had.
    walker.finish_tag_text();

    let captures = walker.captures;
    let content = walker
        .finished_root
        .map(|root| {
            // The reference flattens from the note-content element's
            // children with an empty path — the root's own name never
            // enters a section path.
            let sections = match &root {
                ContentNode::Element { children, .. } => {
                    let mut sections = Vec::new();
                    let root_path: Rc<str> = Rc::from("");
                    for child in children {
                        sections.extend(extract_content_sections(child, &root_path, 1));
                    }
                    sections
                }
                ContentNode::Text(text) => {
                    vec![ContentSection {
                        text: text.clone(),
                        xml_path: Rc::from(""),
                    }]
                }
            };
            split_and_group_sections_into_lines(&sections)
        })
        .unwrap_or_default();

    Ok(TomboyNote {
        title: captures.title.unwrap_or_else(|| "Untitled".to_string()),
        content,
        tags: captures.tag_list,
        created_ms: captures.create_date.as_deref().and_then(parse_tomboy_date),
        changed_ms: captures
            .last_change_date
            .as_deref()
            .and_then(parse_tomboy_date),
    })
}

/// The first-descendant captures a `.note` document offers
/// (`querySelector` returns the first match in document order).
#[derive(Debug, Default)]
struct Captures {
    title: Option<String>,
    /// Text inside `<tags>` not yet moved to `tag_list`.
    tags: Option<String>,
    tag_list: Vec<String>,
    create_date: Option<String>,
    last_change_date: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureTarget {
    Title,
    Tags,
    CreateDate,
    LastChangeDate,
}

impl CaptureTarget {
    fn slot_mut(self, captures: &mut Captures) -> &mut Option<String> {
        match self {
            CaptureTarget::Title => &mut captures.title,
            CaptureTarget::Tags => &mut captures.tags,
            CaptureTarget::CreateDate => &mut captures.create_date,
            CaptureTarget::LastChangeDate => &mut captures.last_change_date,
        }
    }
}

/// Walks the pull events, capturing the scalar fields and building the
/// note-content subtree.
struct DocumentWalker {
    captures: Captures,
    /// The open capture: target plus the element depth it opened at.
    capture: Option<(CaptureTarget, usize)>,
    /// Element depth of the open `<text>`, when inside one.
    text_depth: Option<usize>,
    /// Element depth of the open `<note-content>`, when inside one.
    content_depth: Option<usize>,
    /// Forest builder for the note-content subtree: (element name,
    /// children so far). The bottom entry is note-content itself.
    content_stack: Vec<(String, Vec<ContentNode>)>,
    /// Depth of the element most recently opened (and not yet closed).
    element_depth: usize,
    /// The completed note-content tree, once its close tag arrives.
    finished_root: Option<ContentNode>,
}

impl DocumentWalker {
    fn new() -> Self {
        Self {
            captures: Captures::default(),
            capture: None,
            text_depth: None,
            content_depth: None,
            content_stack: Vec::new(),
            element_depth: 0,
            finished_root: None,
        }
    }

    fn target_for(name: &str) -> Option<CaptureTarget> {
        match name {
            "title" => Some(CaptureTarget::Title),
            "tags" => Some(CaptureTarget::Tags),
            "create-date" => Some(CaptureTarget::CreateDate),
            "last-change-date" => Some(CaptureTarget::LastChangeDate),
            _ => None,
        }
    }

    /// Every element boundary inside `<tags>` ends a tag: the whitespace
    /// between two `<tag>` elements must not join them into one.
    fn finish_tag_text(&mut self) {
        if !matches!(self.capture, Some((CaptureTarget::Tags, _))) {
            return;
        }
        if let Some(text) = &mut self.captures.tags {
            let tags = split_tag_list(text);
            text.clear();
            self.captures.tag_list.extend(tags);
        }
    }

    fn on_start(&mut self, name: &str, self_closing: bool) -> Result<(), XmlError> {
        if self_closing {
            // Empty elements carry no text; nothing to capture or build.
            return Ok(());
        }
        self.finish_tag_text();
        self.element_depth += 1;
        if self.element_depth > MAX_CONTENT_DEPTH {
            return Err(XmlError::new("xml nesting too deep"));
        }

        if self.content_depth.is_some() {
            // Inside note-content: open another subtree element.
            self.content_stack.push((name.to_string(), Vec::new()));
        } else if name == "note-content" && self.text_depth.is_some() {
            // note-content starts (querySelector scope: inside <text>).
            self.content_depth = Some(self.element_depth);
            self.content_stack.push((name.to_string(), Vec::new()));
            return Ok(());
        } else if name == "text" && self.text_depth.is_none() {
            self.text_depth = Some(self.element_depth);
            return Ok(());
        }

        if self.capture.is_none() {
            if let Some(target) = Self::target_for(name) {
                if target.slot_mut(&mut self.captures).is_none() {
                    self.capture = Some((target, self.element_depth));
                }
            }
        }
        Ok(())
    }

    fn on_text(&mut self, text: &str) {
        if let Some((target, _)) = self.capture {
            let slot = target.slot_mut(&mut self.captures);
            slot.get_or_insert_with(String::new).push_str(text);
        }
        if self.content_depth.is_some() {
            if let Some((_, children)) = self.content_stack.last_mut() {
                children.push(ContentNode::Text(text.to_string()));
            }
        }
    }

    fn on_end(&mut self, _name: &str) {
        self.finish_tag_text();
        let closing_depth = self.element_depth;

        if self.content_depth == Some(closing_depth) {
            // Fold the closed element into its parent, or finish the tree
            // when the bottom (note-content) entry closes.
            if let Some((name, children)) = self.content_stack.pop() {
                let node = ContentNode::Element { name, children };
                match self.content_stack.last_mut() {
                    Some((_, parent_children)) => parent_children.push(node),
                    None => {
                        self.finished_root = Some(node);
                        self.content_depth = None;
                    }
                }
            }
        } else if self.content_depth.is_some() {
            if let Some((name, children)) = self.content_stack.pop() {
                let node = ContentNode::Element { name, children };
                if let Some((_, parent_children)) = self.content_stack.last_mut() {
                    parent_children.push(node);
                }
            }
        }

        if self
            .capture
            .as_ref()
            .is_some_and(|(_, depth)| *depth == closing_depth)
        {
            self.capture = None;
        }
        if self.text_depth == Some(closing_depth) {
            self.text_depth = None;
        }
        if closing_depth > 0 {
            self.element_depth -= 1;
        }
    }
}

/// Recursively flatten a content subtree into path-tagged sections,
/// mirroring the reference's `extractContentSections`. Depth-capped so a
/// hostile tree cannot overflow the stack.
fn extract_content_sections(
    node: &ContentNode,
    current_path: &Rc<str>,
    depth: usize,
) -> Vec<ContentSection> {
    if depth > MAX_CONTENT_DEPTH {
        return Vec::new();
    }
    let mut sections = Vec::new();
    match node {
        ContentNode::Text(text) => {
            if !text.is_empty() {
                sections.push(ContentSection {
                    text: text.clone(),
                    xml_path: Rc::clone(current_path),
                });
            }
        }
        ContentNode::Element { name, children } => {
            const MAX_XML_PATH_SEGMENT: usize = 64;
            const MAX_XML_PATH_BYTES: usize = 512;
            let seg = if name.len() > MAX_XML_PATH_SEGMENT {
                "_"
            } else {
                name.as_str()
            };
            let new_path: Rc<str> = if current_path.is_empty() {
                Rc::from(seg)
            } else if current_path.len() + 1 + seg.len() > MAX_XML_PATH_BYTES {
                Rc::clone(current_path)
            } else {
                Rc::from(format!("{current_path}/{seg}"))
            };
            for child in children {
                sections.extend(extract_content_sections(child, &new_path, depth + 1));
            }
        }
    }
    sections
}

/// Split sections at line breaks and group them into lines. Blank line
/// segments vanish (an empty segment contributes nothing) and each break
/// ends the current line.
fn split_and_group_sections_into_lines(sections: &[ContentSection]) -> Vec<ContentLine> {
    // Step 1: split sections containing line breaks into multiple sections.
    let mut expanded: Vec<ContentSection> = Vec::new();
    for section in sections {
        let pieces: Vec<&str> = section.text.split('\n').collect();
        for (index, piece) in pieces.iter().enumerate() {
            if !piece.is_empty() {
                expanded.push(ContentSection {
                    text: (*piece).to_string(),
                    xml_path: Rc::clone(&section.xml_path),
                });
            }
            if index < pieces.len() - 1 {
                expanded.push(ContentSection {
                    text: "\n".to_string(),
                    xml_path: Rc::from("newline"),
                });
            }
        }
    }

    // Step 2: group sections into lines.
    let mut lines: Vec<ContentLine> = Vec::new();
    let mut current = ContentLine::default();
    for section in expanded {
        if &*section.xml_path == "newline" {
            lines.push(std::mem::take(&mut current));
        } else {
            current.sections.push(section);
        }
    }
    if !current.sections.is_empty() {
        lines.push(current);
    }
    lines
}

/// Parse a Tomboy date (`2025-09-10T21:11:41,964692Z` — comma decimal
/// separator) into Unix epoch milliseconds.
fn parse_tomboy_date(date_str: &str) -> Option<i64> {
    if date_str.is_empty() {
        return None;
    }
    let standard = date_str.replace(',', ".");
    time::unix_ms_from_iso8601(&standard)
}

/// Render epoch milliseconds the way the reference frontmatter does:
/// `YYYY-MM-DDTHH:MM:SS` in UTC, second precision, no zone suffix.
fn format_frontmatter_date(ms: i64) -> String {
    time::iso8601_from_unix_ms(ms).chars().take(19).collect()
}

/// The tags in one `<tag>` element's text, or in text put straight into
/// `<tags>`; both may list several, separated by commas.
fn split_tag_list(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(str::to_string)
        .collect()
}

/// Escape the markdown special characters that would otherwise restructure
/// a plain text run (`\\ ` * _ [ ] #`).
fn escape_markdown_special_chars(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '#') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A code span holding `text` as it is: escapes do not work inside one, so
/// the delimiter is a backtick run longer than any in the text.
fn code_span(text: &str) -> String {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest + 1);
    // Padding keeps a backtick at the edge apart from the delimiter.
    let pad = if text.starts_with('`') || text.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{text}{pad}{fence}")
}

/// The text of a `link:url` element, never escaped: a backslash would become
/// part of the address. An address holding characters Markdown reads as
/// formatting goes into angle brackets, which take only one with a scheme
/// (the element may also hold `www.` text or a file path).
fn url_text(url: &str) -> String {
    let special =
        url.contains(['\\', '`', '*', '_', '[', ']']) || url.contains("~~") || url.contains("==");
    let has_scheme = url.split_once(':').is_some_and(|(scheme, _)| {
        (2..=32).contains(&scheme.len())
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    let fits = !url.contains(|c: char| c.is_whitespace() || c.is_control() || "<>".contains(c));
    if special && has_scheme && fits {
        format!("<{url}>")
    } else {
        url.to_string()
    }
}

/// The markdown tag pair for one formatting path fragment.
fn markdown_tag(format: &str) -> (&'static str, &'static str) {
    match format {
        "bold" => ("**", "**"),
        "italic" => ("*", "*"),
        "strikethrough" => ("~~", "~~"),
        "highlight" => ("==", "=="),
        _ => ("", ""),
    }
}

/// The formatting dimensions spans open for, in canonical order. Monospace
/// is not one of them: a code span shows any markup inside it as text, so it
/// is written around the text itself, inside all the others.
const FORMATS: [&str; 4] = ["strikethrough", "highlight", "bold", "italic"];

/// Per-line formatting state: which spans are open, in nesting order.
struct FormatStream {
    /// Open spans: (format slot, close tag), bottom = outermost.
    stack: Vec<(usize, &'static str)>,
    out: String,
    /// Whitespace stripped off the previous section's tail, emitted before
    /// the next section's head (always outside formatting).
    pending_leading: String,
}

impl FormatStream {
    fn new() -> Self {
        Self {
            stack: Vec::new(),
            out: String::new(),
            pending_leading: String::new(),
        }
    }

    /// Which of the formats this section's path turns on.
    fn formats_for(section: &ContentSection, bold_ignored: bool, drop_strike: bool) -> [bool; 4] {
        let mut active = [false; 4];
        for (idx, format) in FORMATS.iter().enumerate() {
            let on = section.xml_path.contains(format)
                && !(*format == "bold" && bold_ignored)
                && !(*format == "strikethrough" && drop_strike);
            active[idx] = on;
        }
        active
    }

    /// Close the spans the next section no longer carries, and those opened
    /// inside them (nesting stays proper; `open_new` reopens the ones that
    /// continue).
    fn close_inactive(&mut self, next: &[bool; 4]) {
        let Some(lowest) = self.stack.iter().position(|(idx, _)| !next[*idx]) else {
            return;
        };
        for (_, close) in self.stack.drain(lowest..).rev() {
            self.out.push_str(close);
        }
    }

    /// Open tags for formats that are not open yet, in canonical order.
    fn open_new(&mut self, next: &[bool; 4]) {
        for (idx, format) in FORMATS.iter().enumerate() {
            if next[idx] && !self.stack.iter().any(|(open, _)| *open == idx) {
                let (open, close) = markdown_tag(format);
                self.out.push_str(open);
                self.stack.push((idx, close));
            }
        }
    }
}

/// How a section's text is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextKind {
    Plain,
    /// Monospace text; a URL in it is text too.
    Code,
    /// An internal link, also in monospace: in a code span it would not be
    /// a link.
    Link,
    Url,
}

impl TextKind {
    fn of(section: &ContentSection) -> Self {
        let path = &section.xml_path;
        if path.contains("link:internal") || path.contains("link:inner") {
            Self::Link
        } else if path.contains("monospace") {
            Self::Code
        } else if path.contains("link:url") {
            Self::Url
        } else {
            Self::Plain
        }
    }
}

/// Whitespace split of one section's text: leading, core, trailing. A
/// whitespace-only text counts as leading only.
fn extract_whitespace(text: &str) -> (&str, &str, &str) {
    let leading_end = text
        .char_indices()
        .find(|(_, c)| !c.is_whitespace())
        .map(|(idx, _)| idx)
        .unwrap_or(text.len());
    if leading_end == text.len() {
        return (text, "", "");
    }
    let trailing_start = text[leading_end..]
        .char_indices()
        .rev()
        .find(|(_, c)| !c.is_whitespace())
        .map(|(idx, c)| leading_end + idx + c.len_utf8())
        .unwrap_or(leading_end);
    (
        &text[..leading_end],
        &text[leading_end..trailing_start],
        &text[trailing_start..],
    )
}

/// Whether every section of a line is struck through (the simplified
/// completed-todo test the reference uses).
fn is_fully_strikethrough(sections: &[ContentSection]) -> bool {
    sections
        .iter()
        .all(|s| s.xml_path.contains("strikethrough"))
}

/// Whether a heading/title reads as a todo list marker (`to do`, `todo`).
fn is_todo_title(title: &str) -> bool {
    let lower = title.to_lowercase();
    lower.contains("to do") || lower.contains("todo")
}

/// The conversion state shared by one note's lines (todo context).
pub struct TomboyCoreConverter {
    settings: TomboySettings,
    /// The vault folder the notes land in: on Windows its length decides
    /// where a long title is cut, in links as in file names.
    folder: String,
    /// Level of the heading that turned todo mode on, when on.
    todo_heading_level: Option<usize>,
}

impl Default for TomboyCoreConverter {
    fn default() -> Self {
        Self::new(TomboySettings::default())
    }
}

impl TomboyCoreConverter {
    pub fn new(settings: TomboySettings) -> Self {
        Self {
            settings,
            folder: String::new(),
            todo_heading_level: None,
        }
    }

    pub fn in_folder(mut self, folder: &str) -> Self {
        self.folder = folder.to_string();
        self
    }

    fn update_todo_context(&mut self, level: usize, text: &str) {
        if self
            .todo_heading_level
            .is_none_or(|current| level <= current)
        {
            self.todo_heading_level = if is_todo_title(text) {
                Some(level)
            } else {
                None
            };
        }
    }

    fn todo_mode(&self) -> bool {
        self.settings.todo_enabled && self.todo_heading_level.is_some()
    }

    /// Render one line's sections through the formatting stream. The same
    /// rules the reference applies: whitespace always sits outside
    /// formatting, spans open in canonical order and close in reverse, and
    /// internal links become wikilinks with sanitized link text.
    fn format_line(
        &self,
        sections: &[ContentSection],
        bold_ignored: bool,
        drop_strike: bool,
    ) -> String {
        // Neighboring code runs of one format become one span: the backticks
        // of two spans side by side would run together.
        let mut runs: Vec<(TextKind, [bool; 4], Cow<str>)> = Vec::new();
        for section in sections {
            let kind = TextKind::of(section);
            let formats = FormatStream::formats_for(section, bold_ignored, drop_strike);
            match runs.last_mut() {
                Some((TextKind::Code, last, text))
                    if kind == TextKind::Code && *last == formats =>
                {
                    text.to_mut().push_str(&section.text);
                }
                _ => runs.push((kind, formats, Cow::Borrowed(&section.text))),
            }
        }

        let mut stream = FormatStream::new();
        for (kind, next, text) in &runs {
            let (leading, core, trailing) = extract_whitespace(text);
            stream.close_inactive(next);
            stream
                .out
                .push_str(&std::mem::take(&mut stream.pending_leading));
            if core.is_empty() {
                // Formatting around nothing would show its markers, and a
                // span still open must not end in a space.
                if stream.stack.is_empty() {
                    stream.out.push_str(leading);
                } else {
                    stream.pending_leading.push_str(leading);
                }
                continue;
            }
            stream.out.push_str(leading);
            stream.open_new(next);
            let written = match kind {
                TextKind::Plain => escape_markdown_special_chars(core),
                TextKind::Code => code_span(core),
                // Link text goes through the same sanitization the target
                // note's file name went through, so the link still matches.
                TextKind::Link => format!("[[{}]]", util::sanitize_file_name(core, &self.folder)),
                TextKind::Url => url_text(core),
            };
            stream.out.push_str(&written);
            stream.pending_leading = trailing.to_string();
        }

        // Close anything still open, preserving nesting order.
        while let Some((_, close)) = stream.stack.pop() {
            stream.out.push_str(close);
        }
        stream.out
    }

    /// Convert parsed content lines to markdown.
    fn convert_structured_content(&mut self, content_lines: &[ContentLine]) -> String {
        let mut result = String::new();

        for (line_index, line) in content_lines.iter().enumerate() {
            // Lists are recognized from the first section's path.
            let mut list_prefix = String::new();
            let mut completed_item = false;
            if let Some(first) = line.sections.first() {
                if first.xml_path.contains("list-item") {
                    // Depth: how many nested `list` levels wrap the item
                    // beyond the outermost (the reference counts `/list/`
                    // occurrences in the path).
                    let depth = first.xml_path.matches("/list/").count();
                    let indent = "    ".repeat(depth);
                    if self.todo_mode() {
                        completed_item = is_fully_strikethrough(&line.sections);
                        let state = if completed_item { "[x]" } else { "[ ]" };
                        list_prefix = format!("{indent}- {state} ");
                    } else {
                        list_prefix = format!("{indent}- ");
                    }
                }
            }

            // Headings: every section on the line shares a size/bold path.
            let mut heading_prefix = String::new();
            let mut bold_consumed = false;
            if !line.sections.is_empty() && list_prefix.is_empty() {
                let all_bold = line.sections.iter().all(|s| s.xml_path.contains("bold"));
                let all_huge = line
                    .sections
                    .iter()
                    .all(|s| s.xml_path.contains("size:huge"));
                let all_large = line
                    .sections
                    .iter()
                    .all(|s| s.xml_path.contains("size:large"));

                if all_bold || all_huge || all_large {
                    let mut level = 6usize;
                    if all_huge {
                        level -= 4;
                    } else if all_large {
                        level -= 2;
                    }
                    if all_bold {
                        level -= 1;
                        bold_consumed = true;
                    }
                    heading_prefix = format!("{} ", "#".repeat(level));

                    let heading_text: String = line
                        .sections
                        .iter()
                        .map(|s| s.text.as_str())
                        .collect::<Vec<_>>()
                        .join("")
                        .trim()
                        .to_string();
                    self.update_todo_context(level, &heading_text);
                }
            }

            let line_text = self.format_line(&line.sections, bold_consumed, completed_item);
            if !heading_prefix.is_empty() {
                result.push_str(&heading_prefix);
                result.push_str(line_text.trim());
            } else {
                result.push_str(&list_prefix);
                result.push_str(&line_text);
            }

            if line_index < content_lines.len() - 1 {
                result.push('\n');
            }
        }

        result
    }

    /// Convert a parsed note to markdown with frontmatter.
    pub fn convert_to_markdown(&mut self, note: &TomboyNote) -> String {
        // The note title seeds the todo context like an H1 heading would.
        self.update_todo_context(1, &note.title);

        let markdown_content = self.convert_structured_content(&note.content);

        let sanitized_title = util::sanitize_file_name(&note.title, &self.folder);
        let information_lost = note.title != sanitized_title;
        let should_keep_title = match self.settings.keep_title {
            KeepTitleMode::Yes => true,
            KeepTitleMode::No => false,
            KeepTitleMode::Automatic => information_lost,
        };

        let mut lines: Vec<String> = markdown_content.split('\n').map(str::to_string).collect();
        let escaped_title = escape_markdown_special_chars(&note.title);
        if lines
            .first()
            .is_some_and(|first| first.trim() == escaped_title.trim())
        {
            if should_keep_title {
                lines[0] = format!("# {}", note.title);
            } else {
                let mut start = 1usize;
                while start < lines.len() && lines[start].trim().is_empty() {
                    start += 1;
                }
                lines.drain(..start);
            }
        }
        let markdown_content = lines.join("\n");

        // Frontmatter: created/changed stamps, then notebook tags.
        let mut frontmatter_lines: Vec<String> = vec!["---".to_string()];
        if let Some(created) = note.created_ms {
            frontmatter_lines.push(format!("created: {}", format_frontmatter_date(created)));
        }
        if let Some(changed) = note.changed_ms {
            frontmatter_lines.push(format!("changed: {}", format_frontmatter_date(changed)));
        }

        const NOTEBOOK_PREFIX: &str = "system:notebook:";
        let mut processed_tags: Vec<String> = note
            .tags
            .iter()
            .filter(|tag| tag.starts_with(NOTEBOOK_PREFIX))
            .map(|tag| tag[NOTEBOOK_PREFIX.len()..].to_string())
            .collect();
        if note.tags.iter().any(|tag| tag == "system:template") {
            processed_tags.push("template".to_string());
        }
        if !processed_tags.is_empty() {
            let quoted: Vec<String> = processed_tags
                .iter()
                // A JSON string is a valid YAML double-quoted scalar: a
                // `"` or line break in a tag can no longer end the string
                // and inject frontmatter keys.
                .map(|tag| serde_json::to_string(tag).unwrap_or_default())
                .collect();
            frontmatter_lines.push(format!("tags: [{}]", quoted.join(", ")));
        }

        let frontmatter = if frontmatter_lines.len() > 1 {
            frontmatter_lines.push("---".to_string());
            format!("{}\n\n", frontmatter_lines.join("\n"))
        } else {
            String::new()
        };

        frontmatter + &markdown_content
    }
}
