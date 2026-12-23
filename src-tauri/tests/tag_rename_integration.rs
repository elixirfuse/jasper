// Vault-wide tag rename integration tests (Tags view Rename / Move to / nest).
//
// Coverage: nested rewrite, whole-segment matching (no `#fromage` false
// positive), code/inline-code/URL/link untouched, frontmatter block/inline/
// string forms with and without `#`, case-insensitive match, merge dedupe,
// dry-run count without writes, skip list, invalid target rejected.

use std::path::Path;

use jasper_lib::metadata::{rename_tag_in_vault, validate_tag_name, TagRenameOptions};

fn vault(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().expect("temp vault");
    for (rel, body) in files {
        let p = dir.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
    dir
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap()
}

fn apply(root: &Path, from: &str, to: &str) -> jasper_lib::metadata::TagRenameReport {
    rename_tag_in_vault(root, from, to, &TagRenameOptions::default()).expect("rename ok")
}

#[test]
fn rewrites_exact_and_nested_tags() {
    let d = vault(&[("a.md", "x #proj y #proj/alpha z #proj/alpha/beta.\n")]);
    let r = apply(d.path(), "proj", "work");
    assert_eq!(
        read(d.path(), "a.md"),
        "x #work y #work/alpha z #work/alpha/beta.\n"
    );
    assert_eq!(r.files, vec!["a.md"]);
    assert_eq!(r.occurrences, 3);
}

#[test]
fn move_nested_tag_under_new_parent() {
    let d = vault(&[("a.md", "#a/b and #a/b/c and #a\n")]);
    apply(d.path(), "#a/b", "x/b");
    assert_eq!(read(d.path(), "a.md"), "#x/b and #x/b/c and #a\n");
}

#[test]
fn no_prefix_false_positives() {
    let src = "#fromage #from-x #from_y #xfrom a#from #from\n";
    let d = vault(&[("a.md", src)]);
    apply(d.path(), "from", "to");
    assert_eq!(
        read(d.path(), "a.md"),
        "#fromage #from-x #from_y #xfrom a#from #to\n"
    );
}

#[test]
fn code_links_urls_and_headings_untouched() {
    let src = "# from heading\n`#from` inline\n```\n#from fenced\n```\n[[Note#from]] http://x.com/#from <https://y/#from> #from\n";
    let d = vault(&[("a.md", src)]);
    let r = apply(d.path(), "from", "to");
    assert_eq!(r.occurrences, 1);
    assert_eq!(read(d.path(), "a.md"), src.replace("> #from\n", "> #to\n"));
}

#[test]
fn case_insensitive_match_preserves_rest() {
    let d = vault(&[("a.md", "#Proj/Alpha #PROJ #proj\n")]);
    apply(d.path(), "proj", "Work");
    assert_eq!(read(d.path(), "a.md"), "#Work/Alpha #Work #Work\n");
}

#[test]
fn frontmatter_block_list_with_and_without_hash() {
    let src = "---\ntitle: T\ntags:\n  - from\n  - \"#from/sub\"\n  - other\n---\nbody #from\n";
    let d = vault(&[("a.md", src)]);
    let r = apply(d.path(), "from", "to");
    assert_eq!(
        read(d.path(), "a.md"),
        "---\ntitle: T\ntags:\n  - to\n  - \"#to/sub\"\n  - other\n---\nbody #to\n"
    );
    assert_eq!(r.occurrences, 3);
}

#[test]
fn frontmatter_inline_list_and_string_forms() {
    let d = vault(&[
        ("inline.md", "---\ntags: [from, '#from/x', keep]\n---\n"),
        ("string.md", "---\ntag: from, keep\n---\n"),
        ("space.md", "---\ntags: \"#from keep\"\n---\n"),
        ("nested.md", "---\nmeta:\n  tags: from\n---\n"),
    ]);
    apply(d.path(), "from", "to");
    assert_eq!(
        read(d.path(), "inline.md"),
        "---\ntags: [to, '#to/x', keep]\n---\n"
    );
    assert_eq!(read(d.path(), "string.md"), "---\ntag: to, keep\n---\n");
    assert_eq!(read(d.path(), "space.md"), "---\ntags: \"#to keep\"\n---\n");
    // Only the top-level key is a tag list.
    assert_eq!(
        read(d.path(), "nested.md"),
        "---\nmeta:\n  tags: from\n---\n"
    );
}

#[test]
fn merge_dedupes_frontmatter_lists() {
    let d = vault(&[
        ("block.md", "---\ntags:\n  - a\n  - B\n  - c\n---\n#a #b\n"),
        ("inline.md", "---\ntags: [b, a]\n---\n"),
    ]);
    apply(d.path(), "a", "b");
    assert_eq!(
        read(d.path(), "block.md"),
        "---\ntags:\n  - b\n  - c\n---\n#b #b\n"
    );
    assert_eq!(read(d.path(), "inline.md"), "---\ntags: [b]\n---\n");
}

#[test]
fn dry_run_counts_without_writing_and_skip_list_reports() {
    let d = vault(&[
        ("a.md", "#t\n"),
        ("b.md", "#t #t/x\n"),
        ("dirty.md", "#t\n"),
        ("none.md", "#other\n"),
    ]);
    let opts = TagRenameOptions {
        dry_run: true,
        skip: vec!["dirty.md".into()],
        ..TagRenameOptions::default()
    };
    let r = rename_tag_in_vault(d.path(), "t", "u", &opts).unwrap();
    assert_eq!(r.files, vec!["a.md", "b.md"]);
    assert_eq!(r.occurrences, 3);
    assert_eq!(r.skipped, vec!["dirty.md"]);
    assert_eq!(read(d.path(), "a.md"), "#t\n", "dry run must not write");

    let opts = TagRenameOptions {
        dry_run: false,
        ..opts
    };
    rename_tag_in_vault(d.path(), "t", "u", &opts).unwrap();
    assert_eq!(read(d.path(), "b.md"), "#u #u/x\n");
    assert_eq!(read(d.path(), "dirty.md"), "#t\n", "skipped file untouched");
}

#[test]
fn max_files_cap_truncates() {
    let d = vault(&[("a.md", "#t\n"), ("b.md", "#t\n")]);
    let opts = TagRenameOptions {
        max_files: 1,
        ..TagRenameOptions::default()
    };
    let r = rename_tag_in_vault(d.path(), "t", "u", &opts).unwrap();
    assert!(r.truncated);
    assert_eq!(r.files.len(), 1);
}

#[test]
fn invalid_target_rejected_before_any_write() {
    let d = vault(&[("a.md", "#t\n")]);
    for bad in [
        "",
        "#",
        "has space",
        "123",
        "a//b",
        "a/",
        "/a",
        "a.b",
        "a#b",
    ] {
        assert!(validate_tag_name(bad).is_err(), "{bad:?} should be invalid");
        assert!(rename_tag_in_vault(d.path(), "t", bad, &TagRenameOptions::default()).is_err());
    }
    assert_eq!(read(d.path(), "a.md"), "#t\n");
    assert_eq!(validate_tag_name("#a/b-c_d1").unwrap(), "a/b-c_d1");
    assert_eq!(validate_tag_name("2024y").unwrap(), "2024y");
}

#[test]
fn a_wide_space_before_a_tag_does_not_stop_the_rename() {
    // The no-break space and the CJK full-width space are more than one byte.
    let d = vault(&[("a.md", "\u{a0}[#other] \u{3000}**#x** #from\n")]);
    apply(d.path(), "from", "to");
    assert_eq!(
        read(d.path(), "a.md"),
        "\u{a0}[#other] \u{3000}**#x** #to\n"
    );
}
