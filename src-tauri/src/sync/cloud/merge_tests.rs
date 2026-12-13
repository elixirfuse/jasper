use super::*;

fn clean(text: &str) -> MergeOutcome {
    MergeOutcome::Clean {
        text: text.to_owned(),
    }
}

fn conflicts(text: &str, count: usize) -> MergeOutcome {
    MergeOutcome::Conflicts {
        text: text.to_owned(),
        conflicts: count,
    }
}

#[test]
fn edits_in_different_regions_merge_cleanly() {
    let base = "a\nb\nc\nd\ne\nf\ng\nh\n";
    let local = "A\nb\nc\nd\ne\nf\ng\nh\n";
    let remote = "a\nb\nc\nd\ne\nf\ng\nH\n";
    assert_eq!(
        merge_text(base, local, remote),
        clean("A\nb\nc\nd\ne\nf\ng\nH\n")
    );
}

#[test]
fn one_side_unchanged_takes_the_other() {
    assert_eq!(merge_text("a\n", "a\n", "b\n"), clean("b\n"));
    assert_eq!(merge_text("a\n", "b\n", "a\n"), clean("b\n"));
    // All three identical.
    assert_eq!(merge_text("a\n", "a\n", "a\n"), clean("a\n"));
}

#[test]
fn the_same_change_on_both_sides_is_clean() {
    assert_eq!(merge_text("a\nb\n", "x\nb\n", "x\nb\n"), clean("x\nb\n"));
    // Both sides made the same change next to a real conflict.
    let merged = merge_text("1\n2\n3\n4\n", "1\nTWO\nLOCAL\n4\n", "1\nTWO\nREMOTE\n4\n");
    assert_eq!(merged, conflicts("1\nTWO\nREMOTE\n4\n", 1));
}

#[test]
fn overlapping_edits_take_remote_only_in_the_overlap() {
    let base = "a\nb\nc\nd\ne\nf\ng\n";
    let local = "a\nLOCAL\nc\nd\ne\nf\nG\n";
    let remote = "a\nREMOTE\nc\nd\ne\nf\ng\n";
    // Line b is contested (remote wins); the local edit to line g survives.
    assert_eq!(
        merge_text(base, local, remote),
        conflicts("a\nREMOTE\nc\nd\ne\nf\nG\n", 1)
    );
}

#[test]
fn edits_on_neighbouring_lines_merge() {
    let base = "a\nb\nc\nd\n";
    let local = "a\nB\nc\nd\n";
    let remote = "a\nb\nC\nd\n";
    assert_eq!(merge_text(base, local, remote), clean("a\nB\nC\nd\n"));
}

#[test]
fn every_pair_of_distinct_lines_merges_without_conflict() {
    // Exercises the boundaries around clusters: for every pair of base lines
    // edited on different sides, both edits must survive, adjacent or not.
    for n in [4usize, 9, 30] {
        for i in 0..n {
            for j in 0..n {
                let base: Vec<String> = (0..n).map(|k| format!("{k}\n")).collect();
                let local: Vec<String> = (0..n)
                    .map(|k| format!("{}{}\n", k, if k == i { "L" } else { "" }))
                    .collect();
                let remote: Vec<String> = (0..n)
                    .map(|k| format!("{}{}\n", k, if k == j { "R" } else { "" }))
                    .collect();
                let want: Vec<String> = (0..n)
                    .map(|k| {
                        format!(
                            "{}{}{}\n",
                            k,
                            if k == i { "L" } else { "" },
                            if k == j { "R" } else { "" }
                        )
                    })
                    .collect();
                let (base, local, remote, want) = (
                    base.concat(),
                    local.concat(),
                    remote.concat(),
                    want.concat(),
                );
                if i == j {
                    // Same line: the one honest conflict.
                    assert_eq!(merge_text(&base, &local, &remote), conflicts(&remote, 1));
                } else {
                    assert_eq!(
                        merge_text(&base, &local, &remote),
                        clean(&want),
                        "lines {i} and {j} of {n}"
                    );
                }
            }
        }
    }
}

#[test]
fn two_insertions_at_the_same_point_conflict() {
    let base = "a\nb\n";
    let local = "a\nLOCAL\nb\n";
    let remote = "a\nREMOTE\nb\n";
    assert_eq!(
        merge_text(base, local, remote),
        conflicts("a\nREMOTE\nb\n", 1)
    );
    // At different points, both are kept.
    let local = "a\nLOCAL\nb\n";
    let remote = "a\nb\nREMOTE\n";
    assert_eq!(
        merge_text(base, local, remote),
        clean("a\nLOCAL\nb\nREMOTE\n")
    );
}

#[test]
fn an_insertion_next_to_a_replacement_is_not_a_conflict() {
    // Local replaces line b; remote inserts right after it. No base line is
    // claimed twice, so both apply.
    assert_eq!(
        merge_text("a\nb\n", "a\nB\n", "a\nb\nNEW\n"),
        clean("a\nB\nNEW\n")
    );
    // Remote replaces b; local inserts before it.
    assert_eq!(
        merge_text("a\nb\n", "a\nNEW\nb\n", "a\nB\n"),
        clean("a\nNEW\nB\n")
    );
}

#[test]
fn an_insertion_inside_a_contested_range_is_part_of_the_conflict() {
    // Remote replaces lines b-c; local inserts between them. There is no
    // place to put the local line that both sides would agree on.
    let merged = merge_text("a\nb\nc\nd\n", "a\nb\nNEW\nc\nd\n", "a\nBC\nd\n");
    assert_eq!(merged, conflicts("a\nBC\nd\n", 1));
}

#[test]
fn deletions_merge_and_survive_next_to_edits() {
    assert_eq!(
        merge_text("a\nb\nc\nd\n", "a\nc\nd\n", "a\nb\nd\n"),
        clean("a\nd\n")
    );
    assert_eq!(merge_text("a\nb\n", "a\n", "a\n"), clean("a\n"));
    // Local deletes b, remote edits d.
    assert_eq!(
        merge_text("a\nb\nc\nd\n", "a\nc\nd\n", "a\nb\nc\nD\n"),
        clean("a\nc\nD\n")
    );
    // Deleting a line the other side rewrote is a conflict, resolved remote.
    assert_eq!(
        merge_text("a\nb\nc\n", "a\nc\n", "a\nB\nc\n"),
        conflicts("a\nB\nc\n", 1)
    );
}

#[test]
fn crlf_and_a_missing_final_newline_are_preserved() {
    let merged = merge_text("a\r\nb\r\nc", "a\r\nB\r\nc", "A\r\nb\r\nc");
    assert_eq!(merged, clean("A\r\nB\r\nc"));
    // Local added the final newline; remote is unchanged.
    assert_eq!(merge_text("a\nb", "a\nb\n", "a\nb"), clean("a\nb\n"));
    // Remote appends after a last line that has no newline; local edits the first line.
    assert_eq!(
        merge_text("a\nb", "A\nb", "a\nb\nmore\n"),
        clean("A\nb\nmore\n")
    );
    // Rewriting that last line while the other side appends to it is a real
    // conflict: the line itself ("b" versus "b\n") changed on both sides.
    let merged = merge_text("a\nb", "a\nB", "a\nb\nmore\n");
    assert_eq!(merged, conflicts("a\nb\nmore\n", 1));
}

#[test]
fn block_replacements_of_different_sizes_merge() {
    let base = "x\n1\n2\n3\ny\n7\n8\n9\nz\n";
    let local = "x\nONE\ny\n7\n8\n9\nz\n";
    let remote = "x\n1\n2\n3\ny\nSEVEN\nEIGHT\nNINE\nTEN\nz\n";
    assert_eq!(
        merge_text(base, local, remote),
        clean("x\nONE\ny\nSEVEN\nEIGHT\nNINE\nTEN\nz\n")
    );
}

#[test]
fn inputs_beyond_the_line_cap_are_reported_not_merged() {
    let lines = |n: usize| -> String { (0..n).map(|_| "line\n").collect() };
    // 9000 lines in total: over the cap, so nothing is diffed or merged.
    let base = lines(3_000);
    let local = format!("different\n{}", &base[base.find('\n').unwrap() + 1..]);
    let remote = format!("{}last\n", &base[..base.rfind("line\n").unwrap()]);
    assert_eq!(merge_text(&base, &local, &remote), MergeOutcome::TooLarge);
    // Just inside the cap (7998 lines in total) it merges normally.
    let base = lines(2_666);
    let mut local = base.clone();
    local.push_str("extra\n");
    assert_eq!(merge_text(&base, &local, &base), clean(&local));
}
