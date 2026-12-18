//! Hostile-input regression tests for the Google Keep importer.

use super::*;
use crate::model::SourceEntry;
use crate::vault::MemoryVaultWriter;
use serde_json::json;
use std::time::{Duration, Instant};

fn note_json(extra: serde_json::Value) -> Vec<u8> {
    let mut note = json!({
        "createdTimestampUsec": 1_700_000_000_000_000u64,
        "userEditedTimestampUsec": 1_700_000_000_000_000u64,
        "title": "T",
        "textContent": "body",
    });
    for (key, value) in extra.as_object().unwrap() {
        note[key] = value.clone();
    }
    serde_json::to_vec(&note).unwrap()
}

fn import(entries: Vec<SourceEntry>, opts: &ImportOptions) -> (ImportContext, MemoryVaultWriter) {
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    KeepJsonImporter
        .import(&ctx, &SourceRoot::new(entries), opts, &vault)
        .expect("import runs");
    (ctx, vault)
}

fn file(name: &str, bytes: Vec<u8>) -> SourceEntry {
    SourceEntry::File(SourceFile::from_bytes(name, bytes))
}

/// `levels` zips nested inside each other, a note in the innermost.
fn nested_zip(levels: usize) -> Vec<u8> {
    let mut bytes =
        crate::zipio::write_zip(&[("Keep/Deep.json".to_string(), note_json(json!({})))]).unwrap();
    for level in 0..levels {
        bytes = crate::zipio::write_zip(&[(format!("level-{level}.zip"), bytes)]).unwrap();
    }
    bytes
}

#[test]
fn a_takeout_zip_inside_the_picked_zip_still_imports() {
    let (_, vault) = import(
        vec![file("takeout.zip", nested_zip(1))],
        &ImportOptions::default(),
    );
    assert!(vault.exists("Google Keep/Deep.md"));
}

#[test]
fn zips_nested_past_the_cap_are_reported_not_expanded() {
    // Every nested zip used to recurse unconditionally: a self-containing
    // zip (zip quine) recursed until the stack overflowed, with every
    // level's bytes held in memory.
    let (ctx, vault) = import(
        vec![file("takeout.zip", nested_zip(MAX_NESTED_ZIP_DEPTH + 3))],
        &ImportOptions::default(),
    );
    assert!(!vault.exists("Google Keep/Deep.md"));
    assert!(
        ctx.log()
            .iter()
            .any(|e| e.reason.as_deref().is_some_and(|r| r.contains("nested"))),
        "{:?}",
        ctx.log()
    );
}

#[test]
fn many_labels_and_checklist_items_convert_in_reasonable_time() {
    // Each checklist item re-deduplicated (quadratically) and re-sorted
    // every label, then rescanned the item once per label.
    let count = 5_000;
    let labels: Vec<_> = (0..count)
        .map(|i| json!({ "name": format!("l{i}") }))
        .collect();
    let items: Vec<_> = (0..count)
        .map(|i| json!({ "text": format!("item #l{i}"), "isChecked": false }))
        .collect();
    let bytes = note_json(json!({ "labels": labels, "listContent": items }));
    let started = Instant::now();
    let (_, vault) = import(vec![file("Big.json", bytes)], &ImportOptions::default());
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
    let body = String::from_utf8(vault.read_file("Google Keep/Big.md").unwrap()).unwrap();
    assert!(body.contains("- [ ] item #l4999"));
}

#[test]
fn out_of_range_timestamps_do_not_panic() {
    let template = ImportOptions {
        note_template: Some("{{date}} {{created}} {{modified}}\n{{content}}".into()),
        ..Default::default()
    };
    for usec in [1e300, f64::MAX, 1.0, 9.3e24] {
        let bytes = note_json(json!({
            "createdTimestampUsec": usec,
            "userEditedTimestampUsec": usec,
        }));
        for opts in [ImportOptions::default(), template.clone()] {
            let (_, vault) = import(vec![file("Far.json", bytes.clone())], &opts);
            assert!(vault.exists("Google Keep/Far.md"), "usec {usec}");
        }
    }
}

#[test]
fn attachment_names_with_traversal_stay_inside_the_output_folder() {
    let (_, vault) = import(
        vec![
            file("../../evil.png", vec![1, 2, 3]),
            file(
                "N.json",
                note_json(json!({
                    "attachments": [{ "filePath": "../../evil.png", "mimetype": "image/png" }]
                })),
            ),
        ],
        &ImportOptions::default(),
    );
    for (path, _) in vault.snapshot() {
        assert!(path.starts_with("Google Keep/"), "{path}");
        assert!(!path.contains(".."), "{path}");
    }
}

#[test]
fn deeply_nested_rich_html_does_not_overflow_the_stack() {
    // With no plain text, rich HTML goes through the underline walk, which
    // recursed once per element level.
    let depth = 100_000;
    let html = format!(
        "<p>top</p>{}deep{}",
        "<span>".repeat(depth),
        "</span>".repeat(depth)
    );
    let mut note: serde_json::Value = serde_json::from_slice(&note_json(json!({
        "textContentHtml": html,
    })))
    .unwrap();
    note.as_object_mut().unwrap().remove("textContent");
    let bytes = serde_json::to_vec(&note).unwrap();
    let md = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let (_, vault) = import(vec![file("Deep.json", bytes)], &ImportOptions::default());
            vault
                .snapshot()
                .into_iter()
                .find(|(p, _)| p.ends_with(".md"))
                .map(|(_, b)| String::from_utf8(b).unwrap())
                .unwrap_or_default()
        })
        .unwrap()
        .join()
        .expect("no stack overflow");
    assert!(md.contains("top"), "{md}");
}
