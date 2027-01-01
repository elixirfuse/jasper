//! After a rename or a move every link still opens the note it opened before,
//! in the form it was written in.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::parser::parse_one;
use super::rewriter::{retarget_links, rewrite_links, update_file, Update};
use crate::fsio::{collect_md_files, rename_at};
use jasper_core::link_resolver::LinkIndex;
use jasper_core::vault_io::collect_all_files;

fn vault(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for (rel, text) in files {
        write(&root, rel, text);
    }
    (dir, root)
}

fn write(root: &Path, rel: &str, text: &str) {
    let abs = root.join(rel);
    std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
    std::fs::write(abs, text).unwrap();
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap()
}

/// What each link of each note opens, in text order.
fn targets(root: &Path) -> BTreeMap<String, Vec<Option<String>>> {
    let files = collect_all_files(root);
    let index = LinkIndex::new(&files);
    collect_md_files(root)
        .iter()
        .map(|abs| {
            let rel = abs.strip_prefix(root).unwrap().to_string_lossy();
            let rel = rel.replace('\\', "/");
            let links = parse_one(&std::fs::read_to_string(abs).unwrap()).links;
            let hits = links.iter().map(|l| l.resolve(&index, &rel)).collect();
            (rel, hits)
        })
        .collect()
}

/// Rename on disk and in the links, then check that nothing opens another file.
fn moved(root: &Path, from: &str, to: &str) {
    let follow = |rel: &str| match rel.strip_prefix(from) {
        Some("") => to.to_owned(),
        Some(rest) if rest.starts_with('/') => format!("{to}{rest}"),
        _ => rel.to_owned(),
    };
    let want: BTreeMap<_, _> = targets(root)
        .into_iter()
        .map(|(rel, hits)| {
            let hits: Vec<_> = hits.iter().map(|h| h.as_deref().map(follow)).collect();
            (follow(&rel), hits)
        })
        .collect();
    std::fs::create_dir_all(root.join(to).parent().unwrap()).unwrap();
    rename_at(root, from, to).unwrap();
    let report = rewrite_links(root, from, to).unwrap();
    assert!(report.failed_files.is_empty());
    assert_eq!(targets(root), want, "{from} -> {to}");
}

const EVERY_FORM: &str = "[[My Note]] [[My Note.md#H|x]] ![[Sub/My Note]] [[../Sub/My Note^b]] \
[a](../Sub/My%20Note.md#Part%20A) [b](<../Sub/My Note.md> \"T\") [c](Sub/My%20Note.md) \
[d](My%20Note.md) [e](/Sub/My%20Note.md) [![i](../Sub/pic.png)](../Sub/My%20Note.md)";

fn forms_vault() -> (tempfile::TempDir, PathBuf) {
    vault(&[
        ("Home/Index.md", EVERY_FORM),
        ("Top.md", "[[Sub/My Note]] [r](Sub/My%20Note.md) [[./Sub/My Note]]"),
        ("Sub/Side.md", "[s](My%20Note.md) [s](./My%20Note.md) [[./My Note]]"),
        (
            "Sub/My Note.md",
            "[own](../Home/Index.md) [[../Home/Index|h]] ![p](pic.png) [s](Side.md#X) [[#H]] [me](My%20Note.md) [[Top]]",
        ),
        ("Sub/pic.png", "png"),
    ])
}

#[test]
fn a_rename_keeps_each_written_form() {
    let (_dir, root) = forms_vault();
    moved(&root, "Sub/My Note.md", "Sub/New (1).md");
    assert_eq!(
        read(&root, "Home/Index.md"),
        "[[New (1)]] [[New (1).md#H|x]] ![[Sub/New (1)]] [[../Sub/New (1)^b]] \
[a](../Sub/New%20%281%29.md#Part%20A) [b](<../Sub/New (1).md> \"T\") [c](Sub/New%20%281%29.md) \
[d](New%20%281%29.md) [e](/Sub/New%20%281%29.md) [![i](../Sub/pic.png)](../Sub/New%20%281%29.md)"
    );
    assert_eq!(
        read(&root, "Sub/Side.md"),
        "[s](New%20%281%29.md) [s](./New%20%281%29.md) [[./New (1)]]"
    );
}

#[test]
fn a_move_keeps_links_to_the_note_and_out_of_it() {
    let (_dir, root) = forms_vault();
    moved(&root, "Sub/My Note.md", "Far/Away/My Note.md");
    let own = read(&root, "Far/Away/My Note.md");
    assert!(own.contains("[own](../../Home/Index.md)"), "{own}");
    assert!(own.contains("[[../../Home/Index|h]]"), "{own}");
    // Still right as written (a name is looked for in the vault), so left alone.
    assert!(own.contains("![p](pic.png) [s](Side.md#X)"), "{own}");
    assert!(own.contains("[me](My%20Note.md)"), "{own}");
    assert!(own.ends_with("[[Top]]"), "{own}");
    // And back to where it came from, and up to the vault root.
    moved(&root, "Far/Away/My Note.md", "Sub/My Note.md");
    moved(&root, "Sub/My Note.md", "My Note.md");
}

#[test]
fn a_folder_move_keeps_links_in_and_out_and_inside() {
    let (_dir, root) = forms_vault();
    moved(&root, "Sub", "Deep/Archive");
    let side = read(&root, "Deep/Archive/Side.md");
    assert_eq!(side, "[s](My%20Note.md) [s](./My%20Note.md) [[./My Note]]");
    moved(&root, "Home", "Deep/Home");
}

#[test]
fn every_link_setting_survives_moves_among_same_named_notes() {
    // What formatInternalLink writes: wikilinks on and off, in the three formats.
    let (_dir, root) = vault(&[
        ("README.md", "[[a/README]] [r](a/README.md) [[./b/Spec]]"),
        (
            "a/README.md",
            "[[../README]] [u](../README.md) [[README]] [x](../b/Spec.md)",
        ),
        (
            "b/Spec.md",
            "[[../a/README]] [x](../a/README.md) [v](a/README.md) [[a/README]] [s](Spec.md)",
        ),
        (
            "c/Spec.md",
            "[[./Spec]] [[b/Spec]] [s](Spec.md) [t](../b/Spec.md)",
        ),
    ]);
    moved(&root, "b/Spec.md", "a/Spec.md");
    moved(&root, "a/README.md", "c/README.md");
    moved(&root, "c", "a/c");
    moved(&root, "a/Spec.md", "Plan.md");
}

#[test]
fn non_ascii_and_odd_names_are_written_as_the_link_was() {
    let (_dir, root) = vault(&[
        ("n.md", "[a](Old.md) [b](caf\u{e9}/Old.md) [c](<Old.md>)"),
        ("caf\u{e9}/Old.md", ""),
    ]);
    moved(
        &root,
        "caf\u{e9}/Old.md",
        "caf\u{e9}/\u{c9}t\u{e9} 50% #1.md",
    );
    assert_eq!(
        read(&root, "n.md"),
        "[a](%C3%89t%C3%A9%2050%25%20%231.md) [b](caf\u{e9}/\u{c9}t\u{e9}%2050%25%20%231.md) \
[c](<\u{c9}t\u{e9} 50%25 %231.md>)"
    );
}

#[test]
fn code_urls_and_broken_links_stay_as_written() {
    let text = "`[a](Old.md)` [u](https://x.y/Old.md) [[../Nope/Old]] [n](../Nope.md)\n\n```\n[[Old]]\n```\n";
    let (_dir, root) = vault(&[("A/n.md", text), ("B/Old.md", text)]);
    moved(&root, "B/Old.md", "C/New.md");
    assert_eq!(read(&root, "A/n.md"), text);
    assert_eq!(read(&root, "C/New.md"), text);
}

#[test]
fn a_merge_retargets_links_without_touching_the_targets_own() {
    let (_dir, root) = vault(&[
        (
            "a/Index.md",
            "[s](../b/Source.md) [[Source]] [t](../c/Target.md) [[Target]]",
        ),
        ("c/Target.md", "[d](Detail.md) [s](../b/Source.md)"),
        ("c/Detail.md", ""),
        ("b/Detail.md", ""),
        ("d/e/Target.md", ""),
    ]);
    retarget_links(&root, "b/Source.md", "c/Target.md").unwrap();
    assert_eq!(
        read(&root, "a/Index.md"),
        "[s](../c/Target.md) [[Target]] [t](../c/Target.md) [[Target]]"
    );
    assert_eq!(read(&root, "c/Target.md"), "[d](Detail.md) [s](Target.md)");
}

#[test]
fn canvas_cards_follow_a_moved_canvas() {
    let card = |t: &str| format!(r#"{{"nodes":[{{"id":"1","type":"text","text":"{t}"}}]}}"#);
    let (_dir, root) = vault(&[
        ("a/Board.canvas", &card("[x](../b/Note.md) [[../b/Note]]")),
        ("b/Note.md", ""),
    ]);
    rename_at(&root, "a/Board.canvas", "Board.canvas").unwrap();
    rewrite_links(&root, "a/Board.canvas", "Board.canvas").unwrap();
    let text = read(&root, "Board.canvas");
    assert!(text.contains("[x](b/Note.md) [[./b/Note]]"), "{text}");
}

#[test]
fn an_edit_made_during_the_pass_is_kept() {
    let (_dir, root) = vault(&[("n.md", "[[Old]]")]);
    let abs = root.join("n.md");
    let new = |text: &str| Some((text.replace("Old", "New"), 1));
    let mut runs = 0;
    let done = update_file(&abs, |text| {
        runs += 1;
        if runs == 1 {
            write(&root, "n.md", "[[Old]] typed elsewhere");
        }
        new(text)
    });
    assert_eq!(done, Update::Done(1));
    assert_eq!(read(&root, "n.md"), "[[New]] typed elsewhere");
    // A file that changes every time is reported, not overwritten.
    let mut runs = 0;
    let done = update_file(&abs, |text| {
        runs += 1;
        write(&root, "n.md", &format!("[[New]] again {runs}"));
        new(text)
    });
    assert_eq!((done, runs), (Update::Failed, 2));
    assert_eq!(read(&root, "n.md"), "[[New]] again 2");
}
