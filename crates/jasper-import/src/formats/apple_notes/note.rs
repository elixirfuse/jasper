//! The Apple Notes body converter (port of the reference `convert-note.ts`).
//!
//! A note body is one Unicode string plus a list of `AttributeRun`s covering
//! character ranges. The converter merges adjacent runs carrying identical
//! attributes, splits the merged text into fragments at whitespace/newline
//! boundaries (formatting must not cross lines in the output), then walks the
//! fragments emitting markdown: headings, lists (with nesting), checkboxes,
//! blockquotes, emphasis, highlights, links, inline HTML for underline and
//! superscript, monospaced fences, alignment blocks, attachments, tables, and
//! scans.

use super::db::NotesDb;
use super::proto::{self, style_type, AttributeRun, Document, Note};
use super::text;
use crate::error::{ImportError, Result};

const MAX_INDENT: i32 = 32;

/// Most lines one note may have. Every line becomes fragments that each hold
/// a copy of their run's attributes, hundreds of bytes for one newline.
const MAX_NOTE_LINES: usize = 500_000;

/// UTIs the converter treats specially when rendering attachments.
pub(crate) mod uti {
    pub const DRAWING: &str = "com.apple.paper";
    pub const DRAWING_LEGACY: &str = "com.apple.drawing";
    pub const DRAWING_LEGACY_2: &str = "com.apple.drawing.2";
    pub const HASHTAG: &str = "com.apple.notes.inlinetextattachment.hashtag";
    pub const MENTION: &str = "com.apple.notes.inlinetextattachment.mention";
    pub const INTERNAL_LINK: &str = "com.apple.notes.inlinetextattachment.link";
    pub const MODIFIED_SCAN: &str = "com.apple.paper.doc.scan";
    pub const SCAN: &str = "com.apple.notes.gallery";
    pub const TABLE: &str = "com.apple.notes.table";
    pub const URL_CARD: &str = "public.url";
}

/// What the converter needs from outside the note: the database it came
/// from, the converter toggles, and a vault that resolves attachments and
/// note references into vault paths.
pub(crate) trait NoteContext {
    fn omit_first_line(&self) -> bool;
    fn include_handwriting(&self) -> bool;
    fn strict_line_breaks(&self) -> bool;
    fn db(&self) -> &NotesDb;
    /// Resolve an attachment row to its vault path, writing the file.
    /// `has_fallback` mirrors the reference: the caller reports only when its
    /// fallback also fails.
    fn resolve_attachment(&mut self, id: i64, uti: &str, has_fallback: bool) -> Option<String>;
    /// Report an attachment (`kind`: "Table", "Scan") whose stored data does
    /// not decode. The note keeps its other text and shows a marker there.
    fn report_undecodable(&mut self, kind: &str, note_path: &str, err: ImportError);
    /// Resolve a note row to its vault path (importing it if needed).
    fn resolve_note(&mut self, pk: i64) -> Option<String>;
}

/// Format a wikilink to a vault path (`.md` stripped), with optional
/// display text.
pub(crate) fn link_to(path: &str, display: Option<&str>) -> String {
    let target = path.strip_suffix(".md").unwrap_or(path);
    match display {
        Some(d) if !d.is_empty() => format!("[[{target}|{d}]]"),
        _ => format!("[[{target}]]"),
    }
}

/// The name of the note at a vault path.
pub(crate) fn note_name(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".md").unwrap_or(name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MultiRun {
    None,
    Monospaced,
    Alignment,
    List,
}

#[derive(Debug, Clone)]
struct Fragment {
    attr: AttributeRun,
    fragment: String,
    at_line_start: bool,
}

fn is_list_style(style: i32) -> bool {
    matches!(
        style,
        style_type::DOTTED_LIST
            | style_type::DASHED_LIST
            | style_type::NUMBERED_LIST
            | style_type::CHECKBOX
    )
}

fn is_heading_style(style: i32) -> bool {
    matches!(
        style,
        style_type::TITLE | style_type::HEADING | style_type::SUBHEADING
    )
}

/// Whether a line of this style opens with a marker that only counts at the
/// start of the line.
fn has_line_marker(attr: &AttributeRun) -> bool {
    attr.paragraph_style.as_ref().is_some_and(|ps| {
        is_list_style(ps.style_type) || is_heading_style(ps.style_type) || ps.blockquote != 0
    })
}

fn is_block_attachment(attr: &AttributeRun) -> bool {
    match &attr.attachment_info {
        Some(info) => !info
            .type_uti
            .contains("com.apple.notes.inlinetextattachment"),
        None => false,
    }
}

fn emphasis_marker(color: i32) -> &'static str {
    match color {
        1 => "\u{1F7E3}", // purple
        2 => "\u{1F534}", // pink
        3 => "\u{1F7E0}", // orange
        4 => "\u{1F7E2}", // mint
        5 => "\u{1F535}", // blue
        _ => "",
    }
}

fn emphasise(attr: &AttributeRun, fragment: String) -> String {
    if attr.emphasis_color != 0 {
        format!("=={}{}==", emphasis_marker(attr.emphasis_color), fragment)
    } else {
        fragment
    }
}

/// Equality of two runs across every descriptor field except `length`,
/// with absent scalars comparing equal to their decode defaults.
fn attr_equal(a: &AttributeRun, b: &AttributeRun) -> bool {
    let mut x = a.clone();
    let mut y = b.clone();
    x.length = 0;
    y.length = 0;
    x == y
}

fn convert_align(alignment: i32) -> &'static str {
    match alignment {
        1 => "center",
        2 => "right",
        3 => "justify",
        _ => "left",
    }
}

/// Extract the note identifier from
/// `applenotes:note/([-0-9a-f]+)(?:\?ownerIdentifier=.*)?`.
fn note_uri_identifier(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("applenotes:note/")?;
    let end = rest.find('?').unwrap_or(rest.len());
    let id = &rest[..end];
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return None;
    }
    Some(id.to_string())
}

/// The body converter for one note.
pub(crate) struct NoteConverter {
    note: Note,
    list_number: i32,
    list_indent: Option<i32>,
    multi_run: MultiRun,
    alignment: Option<i32>,
    /// Set while rendering a table cell; see the `uti::TABLE` arm.
    in_table: bool,
    /// Set when the note's name does not hold its whole first line.
    keep_first_line: bool,
}

impl NoteConverter {
    pub fn new(document: Document) -> Self {
        Self {
            note: document.note.unwrap_or_default(),
            list_number: 0,
            list_indent: Some(0),
            multi_run: MultiRun::None,
            alignment: None,
            in_table: false,
            keep_first_line: false,
        }
    }

    /// Keep the first line in the body even when the import drops it.
    pub fn keep_first_line(&mut self) {
        self.keep_first_line = true;
    }

    pub fn note_text(&self) -> &str {
        &self.note.note_text
    }

    /// Merge runs carrying identical attributes, then split each merged
    /// span into line/space fragments so markdown never crosses a newline.
    fn parse_tokens(&self) -> Vec<Fragment> {
        let mut tokens = Vec::new();
        let runs = &self.note.attribute_runs;
        if runs.is_empty() {
            return tokens;
        }
        // Run lengths are NSString lengths (UTF-16 code units), not chars:
        // slicing by chars shifted every run after an astral character.
        let chars: Vec<u16> = self.note.note_text.encode_utf16().collect();
        let mut offset_start = 0usize;
        let mut offset_end = 0usize;
        let mut i = 0usize;
        while i < runs.len() {
            // The merge loop is a literal do/while port; the initial
            // assignment is overwritten before it is read, as upstream.
            #[allow(unused_assignments)]
            let mut attr = runs[i].clone();
            let mut attr_text = String::new();
            #[allow(unused_assignments)]
            let mut next_is_same = true;
            loop {
                let run = &runs[i];
                offset_end += run.length.max(0) as usize;
                if offset_end > chars.len() {
                    offset_end = chars.len();
                }
                // A run boundary inside a surrogate pair decodes to U+FFFD.
                attr_text.push_str(&String::from_utf16_lossy(&chars[offset_start..offset_end]));
                offset_start = offset_end;
                attr = run.clone();
                next_is_same = if i == runs.len() - 1 {
                    false
                } else {
                    attr_equal(run, &runs[i + 1])
                };
                i += 1;
                if !next_is_same {
                    break;
                }
            }
            for fragment in text::split_fragments(&attr_text) {
                if fragment.is_empty() {
                    continue;
                }
                tokens.push(Fragment {
                    attr: attr.clone(),
                    fragment: fragment.to_string(),
                    at_line_start: false,
                });
            }
        }
        tokens
    }

    /// Heading runs that are entirely bold do not need their bold kept: the
    /// heading style already carries the emphasis.
    fn omit_redundant_heading_bold(&self, mut fragments: Vec<Fragment>) -> Vec<Fragment> {
        let mut line_start = 0usize;
        for line_end in 0..=fragments.len() {
            if line_end < fragments.len() && !fragments[line_end].fragment.contains('\n') {
                continue;
            }
            let content: Vec<usize> = (line_start..line_end)
                .filter(|i| text::has_nonspace(&fragments[*i].fragment))
                .collect();
            let style = content
                .first()
                .and_then(|&i| fragments[i].attr.paragraph_style.as_ref())
                .map(|ps| ps.style_type);
            let all_bold = !content.is_empty()
                && content
                    .iter()
                    .all(|&i| !fragments[i].fragment.contains(text::SOFT_RETURN))
                && content.iter().all(|&i| {
                    matches!(
                        fragments[i].attr.font_weight,
                        proto::font_weight::BOLD | proto::font_weight::BOLD_ITALIC
                    )
                });
            if let Some(style) = style {
                if is_heading_style(style) && all_bold {
                    for &i in &content {
                        match fragments[i].attr.font_weight {
                            proto::font_weight::BOLD => {
                                fragments[i].attr.font_weight = proto::font_weight::REGULAR;
                            }
                            proto::font_weight::BOLD_ITALIC => {
                                fragments[i].attr.font_weight = proto::font_weight::ITALIC;
                            }
                            _ => {}
                        }
                    }
                }
            }
            line_start = line_end + 1;
        }
        fragments
    }

    /// Convert the note to markdown. `table` renders a cell's worth of body
    /// (newlines become `<br>`, pipes are escaped) for embedding in a table
    /// row; `parent_note_path` is the importing note's path, used to resolve
    /// note-to-note links.
    pub fn format<C: NoteContext>(
        &mut self,
        ctx: &mut C,
        table: bool,
        parent_note_path: &str,
    ) -> Result<String> {
        self.in_table = table;
        if self.note.note_text.matches('\n').count() > MAX_NOTE_LINES {
            return Err(ImportError::invalid_data("the note has too many lines"));
        }
        let fragments = self.omit_redundant_heading_bold(self.parse_tokens());
        let mut first_line_skip = !table
            && ctx.omit_first_line()
            && !self.keep_first_line
            && self.note.note_text.contains('\n')
            && !text::is_url_line(&text::first_line(&self.note.note_text));

        let mut converted = String::new();
        let mut title_started = false;
        let mut in_blockquote = false;
        // Whether the current line holds only whitespace so far.
        let mut line_is_blank = true;

        for j in 0..fragments.len() {
            let mut frag = fragments[j].clone();
            frag.at_line_start = line_is_blank;
            // A fragment with a newline in it is whitespace throughout.
            line_is_blank = frag.fragment.contains('\n')
                || (line_is_blank && !text::has_nonspace(&frag.fragment));

            if first_line_skip {
                if frag.attr.attachment_info.is_some()
                    || (!title_started
                        && text::has_nonspace(&frag.fragment)
                        && self.leads_nested_list(&fragments, j))
                {
                    first_line_skip = false;
                } else {
                    if text::has_nonspace(&frag.fragment) {
                        title_started = true;
                    }
                    if title_started && frag.fragment.contains('\n') {
                        first_line_skip = false;
                    }
                    continue;
                }
            }

            if frag.at_line_start
                && text::has_nonspace(&frag.fragment)
                && has_line_marker(&frag.attr)
            {
                // Spaces the line started with are already written, and four
                // of them before the marker would make it a code line.
                let line = converted
                    .trim_end_matches(|c| c != '\n' && text::js_whitespace(c))
                    .len();
                converted.truncate(line);
            }

            let line_start = converted.len();
            let mut ends_quote = false;
            if frag.at_line_start && text::has_nonspace(&frag.fragment) {
                let quoted = frag
                    .attr
                    .paragraph_style
                    .as_ref()
                    .is_some_and(|ps| ps.blockquote != 0);
                // Markdown carries a quote on to the next line of text unless
                // a blank line ends it.
                ends_quote = in_blockquote && !quoted && !converted.ends_with("\n\n");
                in_blockquote = quoted;
            }

            self.switch_multi_run(&mut converted, &frag.attr);

            if frag.fragment.contains(text::SOFT_RETURN) {
                let expanded = self.expand_soft_returns(
                    &frag.fragment,
                    &converted,
                    ctx.strict_line_breaks(),
                    &frag.attr,
                );
                frag.fragment = expanded;
            }

            if !text::has_nonspace(&frag.fragment) || self.multi_run == MultiRun::Monospaced {
                converted.push_str(&frag.fragment);
            } else if frag.attr.attachment_info.is_some() {
                frag.fragment = self.format_attachment(&frag.attr, ctx, parent_note_path)?;
                let block = is_block_attachment(&frag.attr);
                if frag.at_line_start && !block {
                    converted.push_str(&self.format_paragraph(&frag));
                } else {
                    converted.push_str(&frag.fragment);
                }
            } else if frag.attr.superscript != 0
                || frag.attr.underlined != 0
                || self.multi_run == MultiRun::Alignment
            {
                converted.push_str(&self.format_html_attr(&mut frag, ctx, parent_note_path)?);
            } else {
                converted.push_str(&self.format_attr(&mut frag, ctx, parent_note_path)?);
            }

            // Code, aligned text and block attachments open with a blank line
            // already; a plain line following a quote needs one inserted.
            if ends_quote && !converted[line_start..].starts_with('\n') {
                converted.insert(line_start, '\n');
            }
        }

        if self.multi_run != MultiRun::None {
            self.switch_multi_run(&mut converted, &AttributeRun::default());
        }
        // The reference returns the conversion verbatim (no trim); leading
        // and trailing structure belongs to the caller.
        let converted = converted.to_string();

        if table {
            // Raw newlines and pipes would split the markdown table row.
            let converted = replace_spacey_newlines(&converted);
            return Ok(converted.replace('|', "&#124;"));
        }

        Ok(converted)
    }

    /// Whether the first non-whitespace fragment after `from` nests deeper
    /// than `from`'s list (a title that parents nested items is kept).
    fn leads_nested_list(&self, fragments: &[Fragment], from: usize) -> bool {
        let Some(style) = fragments[from].attr.paragraph_style.as_ref() else {
            return false;
        };
        if !is_list_style(style.style_type) {
            return false;
        }
        let indent = style.indent_amount;
        for frag in &fragments[from + 1..] {
            if !text::has_nonspace(&frag.fragment) {
                continue;
            }
            return frag
                .attr
                .paragraph_style
                .as_ref()
                .is_some_and(|ps| ps.indent_amount > indent);
        }
        false
    }

    /// Write what [`Self::format_multi_run`] opens or closes before `attr`.
    fn switch_multi_run(&mut self, converted: &mut String, attr: &AttributeRun) {
        let in_code = self.multi_run == MultiRun::Monospaced;
        let prefix = self.format_multi_run(attr);
        // A closing fence only closes on a line of its own, and code that
        // ends the note has no newline after it.
        if in_code && !prefix.is_empty() && !converted.ends_with('\n') {
            converted.push('\n');
        }
        converted.push_str(&prefix);
    }

    /// Format things that cover multiple runs: code fences, list blocks,
    /// alignment blocks.
    fn format_multi_run(&mut self, attr: &AttributeRun) -> String {
        let ps = attr.paragraph_style.as_ref();
        let style_type_value = ps.map(|p| p.style_type);
        let mut prefix = String::new();

        match self.multi_run {
            MultiRun::List => {
                let back_to_zero = ps.map(|p| p.indent_amount) == Some(0);
                let not_list = !matches!(style_type_value, Some(s) if is_list_style(s));
                if (back_to_zero && not_list) || is_block_attachment(attr) {
                    self.multi_run = MultiRun::None;
                }
            }
            MultiRun::Monospaced => {
                if style_type_value != Some(style_type::MONOSPACED) {
                    self.multi_run = MultiRun::None;
                    prefix.push_str("```\n");
                }
            }
            MultiRun::Alignment => {
                // Start a new block when the alignment changes. (A run with
                // no paragraph style reads as alignment 0 — a change.)
                if ps.map(|p| p.alignment) != self.alignment {
                    self.multi_run = MultiRun::None;
                    self.alignment = None;
                    prefix.push_str("</p>\n");
                }
            }
            MultiRun::None => {}
        }

        // Separate since one may end and another start immediately.
        if self.multi_run == MultiRun::None {
            if style_type_value == Some(style_type::MONOSPACED) {
                self.multi_run = MultiRun::Monospaced;
                prefix.push_str("\n```\n");
            } else if matches!(style_type_value, Some(s) if is_list_style(s)) {
                self.multi_run = MultiRun::List;
                // Apple lets users start a list as indented, so add an
                // initial non-indented bit to those.
                if ps.map(|p| p.indent_amount).is_some_and(|v| v != 0) {
                    prefix.push_str("\n- &nbsp;\n");
                }
            } else if ps.map(|p| p.alignment).is_some_and(|v| v != 0) {
                self.multi_run = MultiRun::Alignment;
                self.alignment = ps.map(|p| p.alignment);
                let val = convert_align(self.alignment.unwrap_or(0));
                prefix.push_str(&format!("\n<p style=\"text-align:{val};margin:0\">"));
            }
        }

        prefix
    }

    /// U+2028 soft returns become hard line breaks (spelled out when the
    /// destination has strict line breaks on), keeping list indentation.
    fn expand_soft_returns(
        &self,
        fragment: &str,
        converted: &str,
        strict_line_breaks: bool,
        attr: &AttributeRun,
    ) -> String {
        let style = attr.paragraph_style.as_ref();
        let in_code = self.multi_run == MultiRun::Monospaced;
        let mut indent = if strict_line_breaks && !in_code {
            "  \n".to_string()
        } else {
            "\n".to_string()
        };
        if let Some(ps) = style {
            if !in_code && is_list_style(ps.style_type) {
                let tabs = ps.indent_amount.clamp(0, MAX_INDENT) as usize + 1;
                indent.push_str(&"\t".repeat(tabs));
            }
        }

        let line_start = converted.rfind('\n').map(|i| i + 1).unwrap_or(0);
        let mut on_a_line = text::has_nonspace(&converted[line_start..]);
        let mut out = String::with_capacity(fragment.len());

        for c in fragment.chars() {
            if c == text::SOFT_RETURN {
                out.push_str(if on_a_line { &indent } else { "\n" });
                on_a_line = false;
            } else {
                out.push(c);
                on_a_line = if c == '\n' {
                    false
                } else {
                    on_a_line || !text::js_whitespace(c)
                };
            }
        }
        out
    }

    /// Inline HTML formatting for things markdown cannot express.
    fn format_html_attr<C: NoteContext>(
        &mut self,
        frag: &mut Fragment,
        ctx: &mut C,
        parent_note_path: &str,
    ) -> Result<String> {
        if frag.attr.strikethrough != 0 {
            frag.fragment = format!("<s>{}</s>", frag.fragment);
        }
        if frag.attr.underlined != 0 {
            frag.fragment = format!("<u>{}</u>", frag.fragment);
        }
        match frag.attr.superscript {
            proto::baseline::SUPER => frag.fragment = format!("<sup>{}</sup>", frag.fragment),
            proto::baseline::SUB => frag.fragment = format!("<sub>{}</sub>", frag.fragment),
            _ => {}
        }
        match frag.attr.font_weight {
            proto::font_weight::BOLD => frag.fragment = format!("<b>{}</b>", frag.fragment),
            proto::font_weight::ITALIC => frag.fragment = format!("<i>{}</i>", frag.fragment),
            proto::font_weight::BOLD_ITALIC => {
                frag.fragment = format!("<b><i>{}</i></b>", frag.fragment);
            }
            _ => {}
        }
        if let Some(link) = frag.attr.link.clone() {
            frag.fragment = if note_uri_identifier(&link).is_some() {
                self.get_internal_link(ctx, &link, Some(&frag.fragment), parent_note_path)?
            } else if is_safe_http_url(&link) {
                let escaped_href = escape_html_attr(&link);
                format!(
                    "<a href=\"{escaped_href}\" rel=\"noopener\" class=\"external-link\" target=\"_blank\">{}</a>",
                    frag.fragment
                )
            } else {
                frag.fragment.clone()
            };
        }

        let fragment = std::mem::take(&mut frag.fragment);
        frag.fragment = emphasise(&frag.attr, fragment);

        if frag.at_line_start {
            Ok(self.format_paragraph(frag))
        } else {
            Ok(frag.fragment.clone())
        }
    }

    /// Plain markdown formatting.
    fn format_attr<C: NoteContext>(
        &mut self,
        frag: &mut Fragment,
        ctx: &mut C,
        parent_note_path: &str,
    ) -> Result<String> {
        frag.fragment = text::escape_brackets(&frag.fragment);
        frag.fragment = text::escape_tag_hashes(&frag.fragment);

        match frag.attr.font_weight {
            proto::font_weight::BOLD => frag.fragment = format!("**{}**", frag.fragment),
            proto::font_weight::ITALIC => frag.fragment = format!("*{}*", frag.fragment),
            proto::font_weight::BOLD_ITALIC => frag.fragment = format!("***{}***", frag.fragment),
            _ => {}
        }

        if frag.attr.strikethrough != 0 {
            frag.fragment = format!("~~{}~~", frag.fragment);
        }

        if let Some(link) = frag.attr.link.clone() {
            if !link.is_empty() && link != frag.fragment {
                frag.fragment = if note_uri_identifier(&link).is_some() {
                    let fragment = frag.fragment.clone();
                    self.get_internal_link(ctx, &link, Some(&fragment), parent_note_path)?
                } else {
                    format!("[{}]({})", frag.fragment, link)
                };
            }
        }

        let fragment = std::mem::take(&mut frag.fragment);
        frag.fragment = emphasise(&frag.attr, fragment);

        if frag.at_line_start {
            Ok(self.format_paragraph(frag))
        } else {
            Ok(frag.fragment.clone())
        }
    }

    /// List markers, headings, checkboxes and indentation for a line.
    fn format_paragraph(&mut self, frag: &Fragment) -> String {
        let ps = frag.attr.paragraph_style.as_ref();
        let indent_amount = ps
            .map(|p| p.indent_amount)
            .unwrap_or(0)
            .clamp(0, MAX_INDENT) as usize;
        let indent = "\t".repeat(indent_amount);
        let style = ps.map(|p| p.style_type);
        let mut prelude = if ps.is_some_and(|p| p.blockquote != 0) {
            "> ".to_string()
        } else {
            String::new()
        };

        if self.list_number != 0
            && (style != Some(style_type::NUMBERED_LIST)
                || self.list_indent != ps.map(|p| p.indent_amount))
        {
            self.list_indent = ps.map(|p| p.indent_amount);
            self.list_number = 0;
        }

        match style {
            Some(style_type::TITLE) => return format!("{prelude}# {}", frag.fragment),
            Some(style_type::HEADING) => return format!("{prelude}## {}", frag.fragment),
            Some(style_type::SUBHEADING) => return format!("{prelude}### {}", frag.fragment),
            Some(style_type::DASHED_LIST) | Some(style_type::DOTTED_LIST) => {
                return format!("{prelude}{indent}- {}", frag.fragment);
            }
            Some(style_type::NUMBERED_LIST) => {
                self.list_number += 1;
                return format!("{prelude}{indent}{}. {}", self.list_number, frag.fragment);
            }
            Some(style_type::CHECKBOX) => {
                let done = ps
                    .and_then(|p| p.checklist.as_ref())
                    .is_some_and(|c| c.done.unwrap_or(0) != 0);
                let box_mark = if done { "[x]" } else { "[ ]" };
                return format!("{prelude}{indent}- {box_mark} {}", frag.fragment);
            }
            _ => {}
        }

        // Not a list but indented in line with one.
        if self.multi_run == MultiRun::List {
            prelude.push_str(&indent);
        }
        format!("{prelude}{}", frag.fragment)
    }

    /// Render one attachment reference (hashtags, mentions, link cards,
    /// tables, scans, drawings, media files).
    fn format_attachment<C: NoteContext>(
        &mut self,
        attr: &AttributeRun,
        ctx: &mut C,
        parent_note_path: &str,
    ) -> Result<String> {
        let Some(info) = attr.attachment_info.as_ref() else {
            return Ok(" **(unknown attachment)** ".to_string());
        };
        let identifier = info.attachment_identifier.as_str();
        let db = ctx.db();

        let mut drawing_handwriting: Option<Option<String>> = None;
        let mut target: Option<i64> = None;

        let rendered: Result<Option<String>> = match info.type_uti.as_str() {
            uti::HASHTAG | uti::MENTION => Ok(Some(
                db.string_by_identifier("zalttext", identifier)
                    .unwrap_or_default(),
            )),
            uti::INTERNAL_LINK => {
                let uri = db
                    .string_by_identifier("ztokencontentidentifier", identifier)
                    .unwrap_or_default();
                Ok(Some(self.get_internal_link(
                    ctx,
                    &uri,
                    None,
                    parent_note_path,
                )?))
            }
            // Apple Notes has no tables inside table cells. A cell naming a
            // table (possibly its own) re-entered format_table without bound
            // and overflowed the stack, so a nested table renders empty.
            uti::TABLE if self.in_table => Ok(Some(String::new())),
            uti::TABLE => {
                let blob = db.blob_by_identifier("zmergeabledata1", identifier);
                match blob {
                    Some(bytes) => Ok(Some(
                        super::table::format_table(&bytes, ctx).unwrap_or_else(|err| {
                            ctx.report_undecodable("Table", parent_note_path, err);
                            "**Cannot decode table**".to_string()
                        }),
                    )),
                    None => Ok(Some(String::new())),
                }
            }
            uti::URL_CARD => {
                let title = db
                    .string_by_identifier("ztitle", identifier)
                    .unwrap_or_default();
                let url = db
                    .string_by_identifier("zurlstring", identifier)
                    .unwrap_or_default();
                Ok(Some(format!("[**{title}**]({url})")))
            }
            uti::SCAN => {
                let blob = db.blob_by_identifier("zmergeabledata1", identifier);
                match blob {
                    Some(bytes) => Ok(Some(
                        super::scan::format_scan(&bytes, ctx, parent_note_path).unwrap_or_else(
                            |err| {
                                ctx.report_undecodable("Scan", parent_note_path, err);
                                "**Cannot decode scan**".to_string()
                            },
                        ),
                    )),
                    None => Ok(Some("**Cannot decode scan**".to_string())),
                }
            }
            uti::MODIFIED_SCAN | uti::DRAWING | uti::DRAWING_LEGACY | uti::DRAWING_LEGACY_2 => {
                let row = db.drawing_summary_by_identifier(identifier);
                target = row.as_ref().map(|(pk, _)| *pk);
                drawing_handwriting = row.map(|(_, summary)| summary);
                Ok(None)
            }
            // An actual file on disk (image, audio, video, pdf, vcard) —
            // hundreds of UTIs, so not a named case.
            _ => {
                target = db.media_pk_by_identifier(identifier);
                Ok(None)
            }
        };

        if let Some(rendered) = rendered? {
            return Ok(rendered);
        }

        let Some(id) = target else {
            return Ok(format!(" **(unknown attachment: {})** ", info.type_uti));
        };

        let attachment = ctx.resolve_attachment(id, &info.type_uti, false);
        let mut link = match attachment {
            Some(path) => format!("\n!{}\n", link_to(&path, None)),
            None => " **(error reading attachment)**".to_string(),
        };

        if ctx.include_handwriting() {
            if let Some(Some(summary)) = &drawing_handwriting {
                let quoted = summary.replacen('\n', "\n> ", 1);
                link = format!("\n> [!Handwriting]-\n> {quoted}{link}");
            }
        }
        Ok(link)
    }

    /// `applenotes:note/<uuid>` links resolve to the imported note's path.
    fn get_internal_link<C: NoteContext>(
        &mut self,
        ctx: &mut C,
        uri: &str,
        name: Option<&str>,
        _parent_note_path: &str,
    ) -> Result<String> {
        let Some(identifier) = note_uri_identifier(uri) else {
            return Ok("(unknown file link)".to_string());
        };
        let Some(pk) = ctx.db().pk_by_identifier_upper(&identifier) else {
            return Ok("(unknown file link)".to_string());
        };
        match ctx.resolve_note(pk) {
            // A cell's pipes are escaped, which would make the alias part of
            // the target. No alias, then: the shown text goes beside the link.
            Some(path) if self.in_table => Ok(match name {
                Some(shown) if shown != note_name(&path) => {
                    format!("{shown} ({})", link_to(&path, None))
                }
                _ => link_to(&path, None),
            }),
            Some(path) => Ok(link_to(&path, name)),
            None => Ok("(unknown file link)".to_string()),
        }
    }
}

/// JS `attrText.replace(/ *\n/g, '<br>')`.
fn replace_spacey_newlines(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            // Strip the spaces immediately before the newline (they were
            // already written to `out`).
            while out.ends_with(' ') {
                out.pop();
            }
            out.push_str("<br>");
            i += 1;
        } else {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            out.push_str(&s[start..i]);
        }
    }
    out
}

fn is_safe_http_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

fn escape_html_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spacey_newlines_become_br() {
        assert_eq!(
            replace_spacey_newlines("first\nsecond\nthird"),
            "first<br>second<br>third"
        );
        assert_eq!(replace_spacey_newlines("a  \nb"), "a<br>b");
        assert_eq!(replace_spacey_newlines("no newlines"), "no newlines");
    }

    #[test]
    fn wikilinks_strip_extension() {
        assert_eq!(link_to("Folder/Note.md", None), "[[Folder/Note]]");
        assert_eq!(
            link_to("Folder/Note.md", Some("display")),
            "[[Folder/Note|display]]"
        );
        assert_eq!(link_to("Attachment.png", None), "[[Attachment.png]]");
    }

    #[test]
    fn note_uris_parse() {
        assert_eq!(
            note_uri_identifier("applenotes:note/abc-123"),
            Some("abc-123".to_string())
        );
        assert_eq!(
            note_uri_identifier("applenotes:note/abc?ownerIdentifier=x"),
            Some("abc".to_string())
        );
        assert_eq!(note_uri_identifier("https://example.com"), None);
    }
}
