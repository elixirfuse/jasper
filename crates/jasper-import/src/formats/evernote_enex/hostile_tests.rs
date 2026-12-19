//! Hostile-input regression tests for the ENEX importer: work that must
//! stay linear (or close to it) in the size of the export.

use super::links::{apply_links, prepare_content, PreparedLink};
use super::*;
use crate::context::ImportContext;
use crate::model::{SourceEntry, SourceFile, SourceRoot};
use crate::options::ImportOptions;
use crate::vault::{MemoryVaultWriter, VaultWriter};
use std::time::{Duration, Instant};

fn enex(notes: &str) -> SourceRoot {
    let text = format!("<en-export>{notes}</en-export>");
    SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
        "nb.enex",
        text.into_bytes(),
    ))])
}

fn assert_fast(started: Instant, limit_secs: u64) {
    assert!(
        started.elapsed() < Duration::from_secs(limit_secs),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn many_untitled_notes_plan_in_reasonable_time() {
    // Every untitled note plans as `Untitled.md`; each plan used to scan
    // every earlier draft for every candidate suffix (cubic overall).
    let notes = "<note><content><![CDATA[<en-note>x</en-note>]]></content></note>".repeat(3_000);
    let source = enex(&notes);
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    let started = Instant::now();
    EvernoteEnexImporter
        .import(&ctx, &source, &ImportOptions::default(), &vault)
        .expect("import");
    assert_fast(started, 20);
    assert!(vault.exists("Evernote/nb/Untitled.md"));
    assert!(vault.exists("Evernote/nb/Untitled 2999.md"));
}

#[test]
fn unterminated_anchor_openers_scan_in_linear_time() {
    // `<a ` with no `>` anywhere: each opener used to rescan to the end.
    let content = "<a ".repeat(100_000);
    let started = Instant::now();
    let (out, links) = prepare_content(&content);
    assert_fast(started, 2);
    assert!(links.is_empty());
    assert_eq!(out, content);
}

#[test]
fn stray_angle_brackets_in_a_note_link_body_scan_in_linear_time() {
    let content = format!(
        "<a href=\"evernote:///view/1/s/A/B/\">{}",
        "<".repeat(100_000)
    );
    let started = Instant::now();
    let (_, links) = prepare_content(&content);
    assert_fast(started, 2);
    assert_eq!(links.len(), 1);
}

#[test]
fn many_link_tokens_resolve_in_one_pass() {
    // Replacing every token with its own full-body pass was
    // O(links x body).
    let count = 5_000;
    let links: Vec<PreparedLink> = (0..count)
        .map(|i| PreparedLink {
            token: format!("ENEX-NOTE-LINK-{i}-END"),
            href: "evernote:///view/1/s/A/B/".into(),
            title: format!("T{i}"),
        })
        .collect();
    let mut body = "x".repeat(2_000_000);
    for link in &links {
        body.push_str(&link.token);
        body.push(' ');
    }
    let started = Instant::now();
    let (out, missed) = apply_links(&body, &links, "nb", &Default::default(), "nb");
    assert_fast(started, 5);
    assert_eq!(missed, count);
    assert!(out.contains("[[T0]]"));
    assert!(out.contains("[[T4999]]"));
    assert!(!out.contains("ENEX-NOTE-LINK-"));
}

#[test]
fn adjacent_task_group_markers_share_a_newline_run_without_panicking() {
    // Two task groups back to back: both markers claimed the newline run
    // between them, so the second marker started before the first one
    // ended and the body slice panicked.
    use super::model::EnexTask;
    use super::tasks::place_tasks;
    let task = |title: &str, group: &str| EnexTask {
        title: title.into(),
        open: true,
        sort_weight: "A".into(),
        group_id: group.into(),
        ..Default::default()
    };
    let md = concat!(
        "Before\n\n<ENEX-EN-V10-TASK>g1</ENEX-EN-V10-TASK>\n\n",
        "<ENEX-EN-V10-TASK>g2</ENEX-EN-V10-TASK>\n\nAfter"
    );
    let got = place_tasks(md, &[task("one", "g1"), task("two", "g2")], "");
    assert_eq!(got, "Before\n\n- [ ] one 🔽\n\n- [ ] two 🔽\n\nAfter");

    // Empty groups back to back collapse to one separator.
    let got = place_tasks(md, &[], "");
    assert_eq!(got, "Before\n\nAfter");
}

#[test]
fn many_task_groups_and_tasks_place_in_near_linear_time() {
    // Every first-use marker filtered every task, and every task scanned
    // every placed id: O(markers x tasks).
    use super::model::EnexTask;
    use super::tasks::place_tasks;
    let markers = 10_000;
    let mut md = String::new();
    for i in 0..markers {
        md.push_str(&format!("p\n<ENEX-EN-V10-TASK>g{i}</ENEX-EN-V10-TASK>\n"));
    }
    let tasks: Vec<EnexTask> = (0..100_000)
        .map(|i| EnexTask {
            title: format!("t{i}"),
            sort_weight: format!("{i:08}"),
            group_id: format!("o{i}"),
            ..Default::default()
        })
        .collect();
    let started = Instant::now();
    let got = place_tasks(&md, &tasks, "");
    assert_fast(started, 5);
    assert!(got.starts_with("- [x] t0 🔽\n"));
}

#[test]
fn malformed_quote_before_angle_bracket_does_not_loop_forever() {
    let (out, links) = super::links::prepare_content("<a \">\">x</a>");
    assert!(links.is_empty());
    assert!(out.contains("x"), "{out}");
}

#[test]
fn forged_repeated_note_link_tokens_only_expand_once() {
    let link = super::links::PreparedLink {
        token: "ENEX-NOTE-LINK-0-END".into(),
        href: "https://share.evernote.com/note/".to_string() + &"a".repeat(20_000),
        title: "Target".into(),
    };
    let body = "ENEX-NOTE-LINK-0-END ".repeat(5_000);
    let (out, _) = super::links::apply_links(&body, &[link], "From", &Default::default(), "NB");
    // Only the first occurrence consumes the prepared link; the rest are not amplified.
    assert_eq!(out.matches(&"a".repeat(20_000)).count(), 1);
    assert!(out.len() < 200_000, "output blew up to {} bytes", out.len());
}
