// Note Composer merge: body under per-source headings, frontmatter union
// (target wins, lists unioned), link retargeting, and delete_mode honoring.

use std::fs;
use std::path::PathBuf;

use jasper_lib::note_merge::{merge_notes_at, merge_single_note_at, merge_single_text, merge_text};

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

/// Prose between two `---` rules is not frontmatter: it was dropped, and the
/// source note then deleted.
#[test]
fn a_source_that_opens_with_a_rule_keeps_its_text() {
    let src = "---\nMeeting with Ann went well.\nCall her on Friday\n\n---\n\nNext section\n";
    for target in ["", "---\ntags: [a]\n---\nT\n"] {
        for out in [
            merge_text(target, &[("S.md".into(), src.into())]),
            merge_single_text(target, src, false),
        ] {
            assert!(out.contains(src.trim()), "{out}");
        }
    }
    // Nothing but a heading between the rules.
    let out = merge_text("T\n", &[("S.md".into(), "---\n# Ann\n\n---\nS\n".into())]);
    assert_eq!(out, "T\n\n## S\n\n---\n# Ann\n\n---\nS\n");
    // Comments and blank lines belong to a real block.
    let real = "---\n# note\n\nauthor: Ada\n---\nS\n";
    let out = merge_text("T\n", &[("S.md".into(), real.into())]);
    assert_eq!(out, "---\nauthor: Ada\n---\nT\n\n## S\n\nS\n");
}

#[test]
fn list_union_keeps_each_item_whole() {
    let merge = |target: &str, source: &str| {
        let note = |fm: &str| format!("---\n{fm}\n---\nx\n");
        let out = merge_single_text(&note(target), &note(source), false);
        out["---\n".len()..out.find("\n---\nx").unwrap()].to_owned()
    };
    for (target, source, want) in [
        (
            r#"a: ["Smith, John"]"#,
            r#"a: ["Smith, Jane", 'It''s, ok']"#,
            r#"a: ["Smith, John", "Smith, Jane", 'It''s, ok']"#,
        ),
        (
            "a:\n  - X",
            r#"a: ["Smith, \"J\", Jane", Y]"#,
            "a:\n  - X\n  - \"Smith, \\\"J\\\", Jane\"\n  - Y",
        ),
        // Not one item, or not a list, inside brackets.
        (
            "a: [X]",
            "a:\n  - Smith, Jane",
            "a:\n  - X\n  - Smith, Jane",
        ),
        ("a: [X]", "a:\n  - foo # note", "a:\n  - X\n  - foo # note"),
        ("a: [X]", "a:\n  - b]", "a:\n  - X\n  - b]"),
        ("a: [X]", "a:\n  - \"q, r\"", "a: [X, \"q, r\"]"),
        (
            "a: [[1, 2], {k: 3, l: 4}]",
            "a: [[5, 6]]",
            "a: [[1, 2], {k: 3, l: 4}, [5, 6]]",
        ),
        ("a: [X]", "a:\n  -\n  - Y", "a: [X, Y]"),
        // An apostrophe inside a word opens no quote.
        (
            "a: [don't, can't]",
            "a: [won't]",
            "a: [don't, can't, won't]",
        ),
        // Brackets that do not balance: the target's value stays.
        (r#"a: ["x]"#, "a: [y]", r#"a: ["x]"#),
        ("a: [b] # see [c]", "a: [y]", "a: [b] # see [c]"),
        ("a: [X]", "a:\n  - - b\n    - c", "a: [X]"),
    ] {
        assert_eq!(merge(target, source), want, "{target} + {source}");
    }
}

#[test]
fn merge_keeps_the_first_lines_indentation() {
    for lead in ["", "\n  \n", "---\nk: v\n---\n\n"] {
        let src = format!("{lead}    code1\n    code2\n");
        let out = merge_text("T", &[("S.md".into(), src)]);
        assert!(
            out.ends_with("T\n\n## S\n\n    code1\n    code2\n"),
            "{out:?}"
        );
    }
}

/// A note over the read cap cannot be opened again, so nothing is merged.
#[test]
fn a_merge_too_large_to_read_back_is_refused_before_any_write() {
    let (_d, root) = vault();
    let big = "x".repeat(6 * 1024 * 1024);
    fs::write(root.join("A.md"), &big).unwrap();
    fs::write(root.join("B.md"), &big).unwrap();
    let target = fs::read_to_string(root.join("Target.md")).unwrap();
    let sources = ["A.md".to_string(), "B.md".to_string()];
    for (to, create) in [("Target.md", false), ("New.md", true)] {
        let res = merge_notes_at(&root, &sources, to, create, "permanent");
        assert!(res.is_err(), "{res:?}");
    }
    let single = |to: &str, create| {
        merge_single_note_at(
            &root,
            "A.md",
            to,
            create,
            "permanent",
            false,
            None,
            "",
            "",
            None,
        )
    };
    assert!(single("B.md", false).is_err());
    assert_eq!(fs::read(root.join("A.md")).unwrap().len(), big.len());
    assert_eq!(fs::read(root.join("B.md")).unwrap().len(), big.len());
    assert_eq!(fs::read_to_string(root.join("Target.md")).unwrap(), target);
    assert!(!root.join("New.md").exists());
    // A source that fits still merges, into a new note too.
    single("New.md", true).unwrap();
    assert_eq!(fs::read(root.join("New.md")).unwrap().len(), big.len() + 1);
}
