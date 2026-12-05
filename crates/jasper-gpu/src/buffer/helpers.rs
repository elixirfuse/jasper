use std::collections::VecDeque;

use crate::security::{SecurityError, MAX_DOCUMENT_BYTES, MAX_LINE_BYTES};

use super::{HistoryEntry, CHUNK_LINES, MAX_HISTORY_BYTES, MAX_HISTORY_ENTRIES};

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
