use std::collections::VecDeque;
use std::ops::Range;

use crate::security::{SecurityError, MAX_DOCUMENT_BYTES, MAX_LINE_BYTES};

use super::{HistoryEntry, CHUNK_LINES, MAX_HISTORY_BYTES, MAX_HISTORY_ENTRIES};

/// Computes the slice of lines intersecting a scroll viewport so layout stays O(visible).
pub struct ViewportWindow;

impl ViewportWindow {
    pub fn visible_line_range(
        total_lines: usize,
        scroll_y: f32,
        viewport_height: f32,
        line_height: f32,
        overscan_lines: usize,
    ) -> Range<usize> {
        if total_lines == 0 || viewport_height <= 0.0 || line_height <= 0.0 {
            return 0..0;
        }
        let clamped_scroll = scroll_y.max(0.0);
        let first_visible = (clamped_scroll / line_height).floor() as usize;
        let visible_count = (viewport_height / line_height).ceil() as usize + 1;
        let start = first_visible
            .saturating_sub(overscan_lines)
            .min(total_lines);
        let end = first_visible
            .saturating_add(visible_count)
            .saturating_add(overscan_lines)
            .min(total_lines);
        start..end
    }
}

pub(super) fn split_lines_preserving_terminator(
    s: &str,
    include_trailing_empty: bool,
) -> Vec<String> {
    if s.is_empty() {
        return if include_trailing_empty {
            vec![String::new()]
        } else {
            Vec::new()
        };
    }
    let mut out: Vec<String> = s.split_inclusive('\n').map(str::to_string).collect();
    if include_trailing_empty && s.ends_with('\n') {
        out.push(String::new());
    }
    out
}

pub(super) fn build_chunk_bytes(lines: &[String]) -> Vec<usize> {
    lines
        .chunks(CHUNK_LINES)
        .map(|chunk| chunk.iter().map(String::len).sum())
        .collect()
}

pub(super) fn push_bounded(
    queue: &mut VecDeque<HistoryEntry>,
    total_bytes: &mut usize,
    entry: HistoryEntry,
) {
    let entry_bytes = entry.replaced.len();
    if entry_bytes > MAX_HISTORY_BYTES {
        queue.clear();
        *total_bytes = 0;
        return;
    }
    while queue.len() >= MAX_HISTORY_ENTRIES || (*total_bytes + entry_bytes) > MAX_HISTORY_BYTES {
        let Some(evicted) = queue.pop_front() else {
            break;
        };
        *total_bytes = total_bytes.saturating_sub(evicted.replaced.len());
    }
    *total_bytes += entry_bytes;
    queue.push_back(entry);
}

pub(super) fn validate_document_limits(s: &str) -> Result<(), SecurityError> {
    if s.len() > MAX_DOCUMENT_BYTES {
        return Err(SecurityError::DocumentTooLarge {
            actual: s.len(),
            max: MAX_DOCUMENT_BYTES,
        });
    }
    for (idx, line) in s.split('\n').enumerate() {
        let stripped = line.strip_suffix('\r').unwrap_or(line);
        if stripped.len() > MAX_LINE_BYTES {
            return Err(SecurityError::LineTooLong {
                line: idx,
                actual: stripped.len(),
                max: MAX_LINE_BYTES,
            });
        }
    }
    Ok(())
}
