//! Chunked line-indexed UTF-8 text buffer with bounded undo/redo.
//!
//! Offset-to-line lookup walks per-chunk byte totals (`CHUNK_LINES` lines each),
//! so it is O(N / 64) plus one chunk, not O(log N). Viewport culling is done by
//! GPUI's `list()` in the shell, not by this buffer.

mod helpers;

#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::ops::Range;

use crate::security::{SecurityError, MAX_DOCUMENT_BYTES, MAX_LINE_BYTES};

use helpers::{
    build_chunk_bytes, push_bounded, split_lines_preserving_terminator, validate_document_limits,
};

/// Number of lines aggregated per chunk in [`TextBuffer::chunk_bytes`].
pub(super) const CHUNK_LINES: usize = 64;

/// Maximum number of undo/redo frames retained per buffer.
pub const MAX_HISTORY_ENTRIES: usize = 256;

/// Maximum total byte footprint retained across undo or redo history per buffer (16 MiB).
pub const MAX_HISTORY_BYTES: usize = 16 * 1024 * 1024;

/// Monotonic document revision incremented on every buffer mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Revision(pub u64);

/// Minimal byte-span delta emitted after an edit, undo, or redo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditDelta {
    pub start: usize,
    pub old_end: usize,
    pub new_end: usize,
    pub revision: Revision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HistoryEntry {
    pub start: usize,
    pub end: usize,
    pub replaced: String,
}

#[derive(Debug, Clone, Copy)]
struct LineCol {
    line: usize,
    col: usize,
}

/// Chunked line-oriented UTF-8 document buffer with fast single-line edits and
/// count- and byte-bounded undo/redo history.
#[derive(Debug, Clone)]
pub struct TextBuffer {
    /// Each line retains its trailing `\n` (or `\r\n`) except possibly the last line.
    lines: Vec<String>,
    /// Sum of raw line byte lengths for each `CHUNK_LINES` block.
    chunk_bytes: Vec<usize>,
    total_bytes: usize,
    revision: Revision,
    undo_stack: VecDeque<HistoryEntry>,
    redo_stack: VecDeque<HistoryEntry>,
    undo_bytes: usize,
    redo_bytes: usize,
}

impl Default for TextBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextBuffer {
    /// Creates an empty buffer at revision 0.
    pub fn new() -> Self {
        Self {
            lines: vec![String::new()],
            chunk_bytes: vec![0],
            total_bytes: 0,
            revision: Revision(0),
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            undo_bytes: 0,
            redo_bytes: 0,
        }
    }

    /// Constructs a buffer while enforcing document and per-line security caps.
    pub fn from_str_checked(s: &str) -> Result<Self, SecurityError> {
        validate_document_limits(s)?;
        let lines = split_lines_preserving_terminator(s, true);
        let chunk_bytes = build_chunk_bytes(&lines);
        Ok(Self {
            lines,
            chunk_bytes,
            total_bytes: s.len(),
            revision: Revision(0),
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            undo_bytes: 0,
            redo_bytes: 0,
        })
    }

    pub fn len_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// Reconstructs the full document text.
    pub fn to_text(&self) -> String {
        let mut out = String::with_capacity(self.total_bytes);
        for line in &self.lines {
            out.push_str(line);
        }
        out
    }

    /// Extracts the UTF-8 substring in `range`.
    pub fn slice(&self, range: Range<usize>) -> Result<String, SecurityError> {
        let (start, end) = self.validate_range(&range)?;
        if start.line == end.line {
            return Ok(self.lines[start.line][start.col..end.col].to_string());
        }
        let mut out = String::with_capacity(range.end - range.start);
        out.push_str(&self.lines[start.line][start.col..]);
        for line in &self.lines[start.line + 1..end.line] {
            out.push_str(line);
        }
        out.push_str(&self.lines[end.line][..end.col]);
        Ok(out)
    }

    /// Returns line content without trailing `\n` or `\r\n` in O(1).
    pub fn line_str(&self, line: usize) -> Option<&str> {
        let raw = self.lines.get(line)?;
        let no_nl = raw.strip_suffix('\n').unwrap_or(raw);
        Some(no_nl.strip_suffix('\r').unwrap_or(no_nl))
    }

    /// Resolves a byte offset to its 0-based line index via chunk index + local scan.
    pub fn line_of_offset(&self, byte_offset: usize) -> usize {
        self.locate_offset(byte_offset.min(self.total_bytes)).line
    }

    /// Returns the starting byte offset of `line`, if it exists.
    pub fn offset_of_line(&self, line: usize) -> Option<usize> {
        if line >= self.lines.len() {
            return None;
        }
        let target_chunk = line / CHUNK_LINES;
        let mut offset: usize = self.chunk_bytes[..target_chunk].iter().sum();
        let chunk_start = target_chunk * CHUNK_LINES;
        for l in &self.lines[chunk_start..line] {
            offset += l.len();
        }
        Some(offset)
    }

    /// Replaces `range` with `replacement`, enforcing size/line limits and
    /// recording a count- and byte-bounded undo entry.
    pub fn apply_edit(
        &mut self,
        range: Range<usize>,
        replacement: &str,
    ) -> Result<EditDelta, SecurityError> {
        let (start, end) = self.validate_range(&range)?;

        let new_len = self.total_bytes - (range.end - range.start) + replacement.len();
        if new_len > MAX_DOCUMENT_BYTES {
            return Err(SecurityError::DocumentTooLarge {
                actual: new_len,
                max: MAX_DOCUMENT_BYTES,
            });
        }

        self.validate_edited_line_lengths(start, end, replacement)?;

        let (old_slice, delta) = self.apply_raw_edit(range.start, start, end, replacement);

        push_bounded(
            &mut self.undo_stack,
            &mut self.undo_bytes,
            HistoryEntry {
                start: delta.start,
                end: delta.new_end,
                replaced: old_slice,
            },
        );
        self.redo_stack.clear();
        self.redo_bytes = 0;

        Ok(delta)
    }

    /// Reverts the most recent edit, returning the inverse delta.
    pub fn undo(&mut self) -> Option<EditDelta> {
        let entry = self.undo_stack.pop_back()?;
        self.undo_bytes = self.undo_bytes.saturating_sub(entry.replaced.len());
        let (start, end) = self.validate_range(&(entry.start..entry.end)).ok()?;
        let (current_slice, delta) = self.apply_raw_edit(entry.start, start, end, &entry.replaced);

        push_bounded(
            &mut self.redo_stack,
            &mut self.redo_bytes,
            HistoryEntry {
                start: delta.start,
                end: delta.new_end,
                replaced: current_slice,
            },
        );

        Some(delta)
    }

    /// Reapplies the most recently undone edit, returning the delta.
    pub fn redo(&mut self) -> Option<EditDelta> {
        let entry = self.redo_stack.pop_back()?;
        self.redo_bytes = self.redo_bytes.saturating_sub(entry.replaced.len());
        let (start, end) = self.validate_range(&(entry.start..entry.end)).ok()?;
        let (current_slice, delta) = self.apply_raw_edit(entry.start, start, end, &entry.replaced);

        push_bounded(
            &mut self.undo_stack,
            &mut self.undo_bytes,
            HistoryEntry {
                start: delta.start,
                end: delta.new_end,
                replaced: current_slice,
            },
        );

        Some(delta)
    }

    fn locate_offset(&self, clamped: usize) -> LineCol {
        let mut chunk_start_offset = 0usize;
        let last_chunk = self.chunk_bytes.len().saturating_sub(1);

        for (chunk_idx, &cbytes) in self.chunk_bytes.iter().enumerate() {
            let chunk_end_offset = chunk_start_offset + cbytes;
            if clamped < chunk_end_offset || chunk_idx == last_chunk {
                let first_line = chunk_idx * CHUNK_LINES;
                let end_line = (first_line + CHUNK_LINES).min(self.lines.len());
                let mut cur = chunk_start_offset;
                for line_idx in first_line..end_line {
                    let line_len = self.lines[line_idx].len();
                    if clamped < cur + line_len || line_idx + 1 == self.lines.len() {
                        return LineCol {
                            line: line_idx,
                            col: clamped - cur,
                        };
                    }
                    cur += line_len;
                }
            }
            chunk_start_offset = chunk_end_offset;
        }
        LineCol {
            line: self.lines.len().saturating_sub(1),
            col: 0,
        }
    }

    fn validate_range(&self, range: &Range<usize>) -> Result<(LineCol, LineCol), SecurityError> {
        if range.start > range.end || range.end > self.total_bytes {
            return Err(SecurityError::InvalidEditRange(format!(
                "range {}..{} out of bounds (len {})",
                range.start, range.end, self.total_bytes
            )));
        }
        let start = self.locate_offset(range.start);
        let end = self.locate_offset(range.end);
        if !self.lines[start.line].is_char_boundary(start.col)
            || !self.lines[end.line].is_char_boundary(end.col)
        {
            return Err(SecurityError::InvalidEditRange(
                "edit range is not on UTF-8 char boundaries".to_string(),
            ));
        }
        Ok((start, end))
    }

    fn validate_edited_line_lengths(
        &self,
        start: LineCol,
        end: LineCol,
        replacement: &str,
    ) -> Result<(), SecurityError> {
        let prefix_len = start.col;
        let suffix_raw = &self.lines[end.line][end.col..];
        let suffix_no_nl = suffix_raw.strip_suffix('\n').unwrap_or(suffix_raw);
        let suffix_len = suffix_no_nl
            .strip_suffix('\r')
            .unwrap_or(suffix_no_nl)
            .len();

        if !replacement.contains('\n') {
            let rep_len = replacement.strip_suffix('\r').unwrap_or(replacement).len();
            let resulting_len = prefix_len + rep_len + suffix_len;
            if resulting_len > MAX_LINE_BYTES {
                return Err(SecurityError::LineTooLong {
                    line: start.line,
                    actual: resulting_len,
                    max: MAX_LINE_BYTES,
                });
            }
            return Ok(());
        }

        let mut parts = replacement.split('\n').peekable();
        let mut idx = 0usize;
        while let Some(part) = parts.next() {
            let part_len = part.strip_suffix('\r').unwrap_or(part).len();
            let is_last = parts.peek().is_none();
            let total_line_len = match (idx == 0, is_last) {
                (true, true) => prefix_len + part_len + suffix_len,
                (true, false) => prefix_len + part_len,
                (false, true) => part_len + suffix_len,
                (false, false) => part_len,
            };
            if total_line_len > MAX_LINE_BYTES {
                return Err(SecurityError::LineTooLong {
                    line: start.line + idx,
                    actual: total_line_len,
                    max: MAX_LINE_BYTES,
                });
            }
            idx += 1;
        }
        Ok(())
    }

    fn apply_raw_edit(
        &mut self,
        start_offset: usize,
        start: LineCol,
        end: LineCol,
        replacement: &str,
    ) -> (String, EditDelta) {
        let old_slice = if start.line == end.line {
            self.lines[start.line][start.col..end.col].to_string()
        } else {
            let mut s = String::new();
            s.push_str(&self.lines[start.line][start.col..]);
            for line in &self.lines[start.line + 1..end.line] {
                s.push_str(line);
            }
            s.push_str(&self.lines[end.line][..end.col]);
            s
        };
        let old_slice_len = old_slice.len();
        let old_end = start_offset + old_slice_len;
        let new_end = start_offset + replacement.len();

        // Fast path: pure single-line edit (no newline in deleted span or replacement).
        if start.line == end.line && !replacement.contains('\n') {
            self.lines[start.line].replace_range(start.col..end.col, replacement);
            let chunk_idx = start.line / CHUNK_LINES;
            self.chunk_bytes[chunk_idx] =
                self.chunk_bytes[chunk_idx] - old_slice_len + replacement.len();
        } else {
            let suffix = &self.lines[end.line][end.col..];
            let mut combined = String::with_capacity(start.col + replacement.len() + suffix.len());
            combined.push_str(&self.lines[start.line][..start.col]);
            combined.push_str(replacement);
            combined.push_str(suffix);

            let is_at_doc_end = end.line + 1 == self.lines.len();
            let spliced = split_lines_preserving_terminator(&combined, is_at_doc_end);
            self.lines.splice(start.line..=end.line, spliced);
            self.recompute_chunks_from(start.line / CHUNK_LINES);
        }

        self.total_bytes = self.total_bytes - old_slice_len + replacement.len();
        self.revision.0 += 1;

        (
            old_slice,
            EditDelta {
                start: start_offset,
                old_end,
                new_end,
                revision: self.revision,
            },
        )
    }

    fn recompute_chunks_from(&mut self, from_chunk: usize) {
        let needed_chunks = self.lines.len().div_ceil(CHUNK_LINES).max(1);
        self.chunk_bytes.resize(needed_chunks, 0);
        for chunk_idx in from_chunk..needed_chunks {
            let start = chunk_idx * CHUNK_LINES;
            let end = (start + CHUNK_LINES).min(self.lines.len());
            self.chunk_bytes[chunk_idx] = self.lines[start..end].iter().map(String::len).sum();
        }
    }
}
