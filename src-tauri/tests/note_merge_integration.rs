// Note Composer merge: body under per-source headings, frontmatter union
// (target wins, lists unioned), link retargeting, and delete_mode honoring.

use std::fs;
use std::path::PathBuf;

use jasper_lib::note_merge::{merge_notes_at, merge_text};

fn vault() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::TempDir::new().unwrap();
    let root = d.path().canonicalize().unwrap();
    fs::write(
        root.join("Target.md"),
        "---\ntitle: Target\ntags: [a, b]\naliases:\n  - T\n---\nTarget body\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("Sub")).unwrap();
    fs::write(
        root.join("Sub/Src.md"),
        "---\ntitle: Source\ntags: [b, c]\naliases:\n  - S\nstatus: draft\n---\nSource body\n",
    )
    .unwrap();
    fs::write(root.join("Other.md"), "---\nrating: 5\n---\nOther body").unwrap();
    fs::write(
        root.join("Linker.md"),
        "See [[Src]] and [[Sub/Src|alias]] and [[Other]].",
    )
    .unwrap();
    (d, root)
}

#[test]
fn frontmatter_union_target_wins_lists_unioned() {
    let out = merge_text(
        "---\ntitle: Target\ntags: [a, b]\naliases:\n  - T\n---\nTarget body\n",
        &[(
            "Sub/Src.md".into(),
            "---\ntitle: Source\ntags: [b, c]\naliases:\n  - S\nstatus: draft\n---\nSource body\n"
                .into(),
        )],
    );
    assert!(
        out.starts_with(
            "---\ntitle: Target\ntags: [a, b, c]\naliases:\n  - T\n  - S\nstatus: draft\n---\n"
        ),
        "{out}"
    );
    assert!(
        out.contains("Target body\n\n## Src\n\nSource body\n"),
        "{out}"
    );
}

#[test]
fn merge_without_frontmatter_appends_under_heading() {
    let out = merge_text(
        "Body",
        &[("x.md".into(), "X".into()), ("y.md".into(), "Y".into())],
    );
    assert_eq!(out, "Body\n\n## x\n\nX\n\n## y\n\nY\n");
}

#[test]
fn merge_into_existing_trash_mode_retargets_links() {
    let (_d, root) = vault();
    let rep = merge_notes_at(
        &root,
        &["Sub/Src.md".into(), "Other.md".into()],
        "Target.md",
        false,
        "trash",
    )
    .unwrap();
    assert!(
        rep.sources
            .iter()
            .all(|s| s.merged && s.deleted && s.error.is_none()),
        "{rep:?}"
    );
    let t = fs::read_to_string(root.join("Target.md")).unwrap();
    assert!(t.contains("rating: 5"));
    assert!(t.contains("## Src\n\nSource body"));
    assert!(t.contains("## Other\n\nOther body"));
    assert!(!root.join("Sub/Src.md").exists());
    assert!(
        root.join(".trash/Src.md").exists(),
        "trash mode keeps a copy in .trash"
    );
    let linker = fs::read_to_string(root.join("Linker.md")).unwrap();
    assert!(
        !linker.contains("[[Src]]") && !linker.contains("[[Other]]"),
        "{linker}"
    );
    assert!(linker.contains("[[Target]]"), "{linker}");
    assert!(rep.touched.contains(&"Linker.md".to_string()));
}

#[test]
fn merge_into_new_note_permanent_mode() {
    let (_d, root) = vault();
    let rep = merge_notes_at(&root, &["Other.md".into()], "Merged.md", true, "permanent").unwrap();
    assert!(rep.created);
    assert!(root.join("Merged.md").exists());
    assert!(!root.join("Other.md").exists());
    assert!(!root.join(".trash/Other.md").exists());
    // Creating over an existing note is refused (never overwrite).
    assert!(merge_notes_at(&root, &["Target.md".into()], "Merged.md", true, "trash").is_err());
}

#[test]
fn bad_inputs_rejected_and_partial_reported() {
    let (_d, root) = vault();
    assert!(merge_notes_at(&root, &["Other.md".into()], "x.canvas", false, "trash").is_err());
    assert!(merge_notes_at(&root, &["Other.md".into()], "Target.md", false, "shred").is_err());
    assert!(merge_notes_at(&root, &["../escape.md".into()], "Target.md", false, "trash").is_err());
    // One missing source: the rest still merge; the missing one is reported.
    let rep = merge_notes_at(
        &root,
        &["Nope.md".into(), "Other.md".into(), "Target.md".into()],
        "Target.md",
        false,
        "trash",
    )
    .unwrap();
    let nope = rep.sources.iter().find(|s| s.source == "Nope.md").unwrap();
    assert!(!nope.merged && nope.error.is_some());
    let selfm = rep
        .sources
        .iter()
        .find(|s| s.source == "Target.md")
        .unwrap();
    assert!(!selfm.merged && !selfm.deleted);
    assert!(root.join("Target.md").exists());
}
