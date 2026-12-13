//! Three-way merge for Markdown, and the policy that decides what happens
//! when it cannot merge cleanly.
//!
//! This is a real diff3: line diffs of base→local and base→remote are walked
//! together, and each region changed by only one side is taken from that
//! side. Obsidian instead applies the base→local diff-match-patch onto the
//! remote text, which silently drops any hunk that no longer fits; here a
//! region changed by both sides is always reported, never lost quietly.
//!
//! Edits to neighbouring lines merge, unlike in git: every base line is still
//! claimed by one side only, so the result is unambiguous. What conflicts is
//! any overlap, and two pure insertions at the same point, whose order is
//! genuinely ambiguous.

use diffy::{DiffOptions, Line};
use serde::{Deserialize, Serialize};

/// Inputs beyond this many lines in total are not merged. Two large files
/// edited on two devices at once are rare and a line diff of them would stall
/// the sync thread, so they take the conflict path untouched instead.
pub const MAX_MERGE_LINES: usize = 8_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConflictPolicy {
    /// Combine non-overlapping edits; where both sides changed the same
    /// lines, keep the remote side and write no markers. Obsidian's default.
    #[default]
    Merge,
    /// Keep the remote file and save the local text as a "Conflicted copy".
    ConflictFile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    /// Nothing overlapped; `text` contains every change from both sides.
    Clean { text: String },
    /// `text` is the merge with each conflicting region resolved to the
    /// remote side. The caller decides whether to accept it (and preserve
    /// the local text elsewhere) or to keep both versions.
    Conflicts { text: String, conflicts: usize },
    /// At least one input is too large to diff. Nothing is merged.
    TooLarge,
}

/// Lines of `base` replaced by `repl`, over the half-open range `[start, end)`.
/// An empty range is a pure insertion. The text is owned: the merge is capped
/// at a few thousand lines, so copying them is cheaper than threading diffy's
/// borrow lifetimes through every helper.
struct Change {
    start: usize,
    end: usize,
    repl: Vec<String>,
}

impl Change {
    fn is_insert(&self) -> bool {
        self.start == self.end
    }
}

pub fn merge_text(base: &str, local: &str, remote: &str) -> MergeOutcome {
    if local == remote {
        return MergeOutcome::Clean {
            text: local.to_owned(),
        };
    }
    if local == base {
        return MergeOutcome::Clean {
            text: remote.to_owned(),
        };
    }
    if remote == base {
        return MergeOutcome::Clean {
            text: local.to_owned(),
        };
    }
    let base_lines: Vec<&str> = base.split_inclusive('\n').collect();
    let line_count = base_lines.len()
        + local.split_inclusive('\n').count()
        + remote.split_inclusive('\n').count();
    if line_count > MAX_MERGE_LINES {
        return MergeOutcome::TooLarge;
    }
    let local_changes = changes(base, local);
    let remote_changes = changes(base, remote);

    // Whole change, no base line in common with the other side's next one.
    // Two pure insertions at the same point do share that point.
    let independent = |x: &Change, y: &Change| {
        x.end < y.start || (x.end == y.start && !(x.is_insert() && y.is_insert()))
    };

    let mut out = String::with_capacity(local.len() + remote.len());
    let mut conflicts = 0usize;
    let (mut i, mut j, mut pos) = (0usize, 0usize, 0usize);
    while i < local_changes.len() || j < remote_changes.len() {
        let take_local = i < local_changes.len()
            && (j >= remote_changes.len() || independent(&local_changes[i], &remote_changes[j]));
        let take_remote = j < remote_changes.len()
            && (i >= local_changes.len() || independent(&remote_changes[j], &local_changes[i]));
        if take_local || take_remote {
            let (idx, list) = if take_local {
                (&mut i, &local_changes)
            } else {
                (&mut j, &remote_changes)
            };
            let change = &list[*idx];
            out.push_str(&base_lines[pos..change.start].concat());
            for line in &change.repl {
                out.push_str(line);
            }
            pos = change.end;
            *idx += 1;
            continue;
        }

        // The two changes in hand are known to overlap. Consume both first:
        // two pure insertions at one point cover no base line at all, so a
        // range test alone would never take them and the loop would spin.
        let (first_local, first_remote) = (i, j);
        let lo = local_changes[i].start.min(remote_changes[j].start);
        let mut hi = local_changes[i].end.max(remote_changes[j].end);
        i += 1;
        j += 1;
        // Then grow the cluster to every later change that still shares a
        // base line with it, or is a pure insertion at a point inside it. A
        // change that merely begins where the cluster ends is independent
        // and is applied on its own.
        loop {
            let mut grew = false;
            while local_changes.get(i).is_some_and(|c| c.start < hi) {
                hi = hi.max(local_changes[i].end);
                i += 1;
                grew = true;
            }
            while remote_changes.get(j).is_some_and(|c| c.start < hi) {
                hi = hi.max(remote_changes[j].end);
                j += 1;
                grew = true;
            }
            if !grew {
                break;
            }
        }
        out.push_str(&base_lines[pos..lo].concat());
        pos = hi;
        let window = &base_lines[lo..hi];
        let local_side = render(window, &local_changes[first_local..i], lo);
        let remote_side = render(window, &remote_changes[first_remote..j], lo);
        if local_side == remote_side {
            // Both sides made the same change.
            out.push_str(&remote_side);
        } else {
            conflicts += 1;
            out.push_str(&remote_side);
        }
    }
    out.push_str(&base_lines[pos..].concat());
    if conflicts == 0 {
        MergeOutcome::Clean { text: out }
    } else {
        MergeOutcome::Conflicts {
            text: out,
            conflicts,
        }
    }
}

/// base→side as a list of replaced line ranges, with no context.
fn changes(base: &str, side: &str) -> Vec<Change> {
    let mut options = DiffOptions::new();
    options.set_context_len(0);
    let patch = options.create_patch(base, side);
    patch
        .hunks()
        .iter()
        .map(|hunk| {
            let range = hunk.old_range();
            // diffy numbers ranges the way a unified diff does: 1-based when
            // the range has lines, but already 0-based for a pure insertion
            // (no lines to number). Convert both to 0-based indices.
            let (start, end) = if !range.is_empty() {
                (range.start() - 1, range.end() - 1)
            } else {
                (range.start(), range.end())
            };
            Change {
                start,
                end,
                repl: hunk
                    .lines()
                    .iter()
                    .filter_map(|line| match line {
                        Line::Insert(text) => Some((*text).to_owned()),
                        _ => None,
                    })
                    .collect(),
            }
        })
        .collect()
}

/// One side's version of a window of base lines.
fn render(window: &[&str], changes: &[Change], window_start: usize) -> String {
    let mut out = String::new();
    let mut at = 0;
    for change in changes {
        out.push_str(&window[at..change.start - window_start].concat());
        for line in &change.repl {
            out.push_str(line);
        }
        at = change.end - window_start;
    }
    out.push_str(&window[at..].concat());
    out
}

#[cfg(test)]
#[path = "merge_tests.rs"]
mod tests;
