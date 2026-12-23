// CLI vault verbs: create / append / prepend / rename / move / property:set /
// base:views / files / help — parsing, dispatch gating to the open vault, the
// pure executor against a temp vault, heading-section inserts, and path-escape
// rejection for every write verb.

use std::fs;
use std::path::{Path, PathBuf};

use jasper_lib::cli::ops::{execute_op, insert_text, parse_op, OpResult, TemplateCfg, VaultOp};
use jasper_lib::cli::{dispatch_request, parse_cli_args, CliRequest, DispatchOutcome};
use jasper_lib::{GlobalConfig, VaultEntry, VaultError};

fn vault() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::TempDir::new().unwrap();
    let root = d.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("Notes")).unwrap();
    fs::create_dir_all(root.join("Archive")).unwrap();
    fs::create_dir_all(root.join("Templates")).unwrap();
    fs::write(
        root.join("Notes/Todo.md"),
        "---\ntags: [x]\n---\n# Todo\n\n## Work\n- a\n\n## Home\n- b\n",
    )
    .unwrap();
    fs::write(root.join("Index.md"), "Links: [[Todo]] [[Notes/Todo]]").unwrap();
    fs::write(root.join("Templates/Daily.md"), "# {{title}}\n").unwrap();
    fs::write(
        root.join("Board.base"),
        "views:\n  - name: \"Table\"\n    type: table\n  - name: Kanban\n    type: kanban\n",
    )
    .unwrap();
    (d, root)
}

fn argv(items: &[&str]) -> Vec<String> {
    std::iter::once("jasper")
        .chain(items.iter().copied())
        .map(String::from)
        .collect()
}

fn op(items: &[&str]) -> VaultOp {
    match parse_cli_args(&argv(items), false) {
        CliRequest::Op { op, .. } => op,
        other => panic!("expected Op, got {other:?}"),
    }
}

fn run(root: &Path, items: &[&str]) -> Result<OpResult, VaultError> {
    let tpl = TemplateCfg {
        folder: "Templates".into(),
        ..Default::default()
    };
    execute_op(root, &op(items), &tpl)
}

#[test]
fn parse_verbs_and_usage() {
    assert!(matches!(op(&["help"]), VaultOp::Usage(m) if m.contains("property:set")));
    assert!(
        matches!(op(&["append", "path=a.md"]), VaultOp::Usage(m) if m.contains("needs content="))
    );
    assert_eq!(
        op(&[
            "append",
            "path=a.md",
            "content=\"hi there\"",
            "heading=Work",
            "raw"
        ]),
        VaultOp::Insert {
            path: "a.md".into(),
            content: "hi there".into(),
            heading: Some("Work".into()),
            raw: true,
            prepend: false
        }
    );
    // base:views' own `file=` is not mistaken for the open-file verb.
    assert_eq!(
        op(&["base:views", "file=Board.base"]),
        VaultOp::BaseViews {
            file: "Board.base".into()
        }
    );
    // Unknown bare tokens still parse as command ids (unchanged behavior).
    assert!(matches!(
        parse_cli_args(&argv(&["toggle-bold"]), false),
        CliRequest::Command { .. }
    ));
    assert!(parse_op(&["file=x.md".to_string()]).is_none());
}

#[test]
fn dispatch_only_acts_on_the_open_vault() {
    let mut cfg = GlobalConfig::default();
    cfg.vaults.insert(
        "aaaaaaaaaaaaaaaa".into(),
        VaultEntry {
            path: "/v/a".into(),
            ts: 0,
            open: true,
            temporary: false,
        },
    );
    let req = parse_cli_args(&argv(&["vault=aaaaaaaaaaaaaaaa", "files"]), false);
    assert!(matches!(
        dispatch_request(&cfg, &req, "", Some("aaaaaaaaaaaaaaaa")),
        DispatchOutcome::Op(_)
    ));
    match dispatch_request(&cfg, &req, "", None) {
        DispatchOutcome::Message(m) => assert!(m.contains("not open"), "{m}"),
        o => panic!("{o:?}"),
    }
    // help needs no vault at all.
    let help = parse_cli_args(&argv(&["help"]), false);
    assert!(matches!(
        dispatch_request(&cfg, &help, "", None),
        DispatchOutcome::Message(_)
    ));
}

#[test]
fn create_with_content_template_and_nested_path() {
    let (_d, root) = vault();
    let r = run(
        &root,
        &["create", "path=New/Deep/Note", "content=line1\\nline2"],
    )
    .unwrap();
    assert_eq!(r.written, vec!["New/Deep/Note.md"]);
    assert_eq!(
        fs::read_to_string(root.join("New/Deep/Note.md")).unwrap(),
        "line1\nline2"
    );
    run(&root, &["create", "path=Day.md", "template=Daily"]).unwrap();
    assert_eq!(fs::read_to_string(root.join("Day.md")).unwrap(), "# Day\n");
    // Never overwrites.
    assert!(matches!(
        run(&root, &["create", "path=Day.md"]),
        Err(VaultError::AlreadyExists)
    ));
}

#[test]
fn append_prepend_with_and_without_heading() {
    let (_d, root) = vault();
    run(
        &root,
        &[
            "append",
            "path=Notes/Todo.md",
            "content=- c",
            "heading=Work",
        ],
    )
    .unwrap();
    run(
        &root,
        &[
            "prepend",
            "path=Notes/Todo.md",
            "content=- first",
            "heading=Home",
        ],
    )
    .unwrap();
    run(&root, &["append", "path=Notes/Todo.md", "content=END"]).unwrap();
    run(&root, &["prepend", "path=Notes/Todo.md", "content=TOP"]).unwrap();
    let t = fs::read_to_string(root.join("Notes/Todo.md")).unwrap();
    assert_eq!(
        t,
        "---\ntags: [x]\n---\nTOP\n# Todo\n\n## Work\n- a\n- c\n\n## Home\n- first\n- b\nEND\n"
    );
    assert!(run(
        &root,
        &["append", "path=Notes/Todo.md", "content=x", "heading=Nope"]
    )
    .is_err());
}

#[test]
fn raw_disables_newline_handling() {
    assert_eq!(
        insert_text("abc", "\\nX", None, true, false).unwrap(),
        "abc\\nX"
    );
    assert_eq!(
        insert_text("abc", "X", None, false, false).unwrap(),
        "abc\nX\n"
    );
    // Heading section ends at the next heading of the same or higher level.
    let doc = "# A\none\n## Sub\ntwo\n# B\nthree\n";
    assert_eq!(
        insert_text(doc, "new", Some("A"), false, false).unwrap(),
        "# A\none\n## Sub\ntwo\nnew\n# B\nthree\n"
    );
}

#[test]
fn a_comment_in_code_or_properties_is_no_heading() {
    let append = |doc: &str, heading: &str| insert_text(doc, "- two", Some(heading), false, false);
    for (open, close) in [("```bash", "```"), ("~~~", "~~~~"), ("  ```", "  ```")] {
        let doc = format!("# Tasks\n\n{open}\n# install deps\n{close}\n\n- one\n\n# Next\n");
        let want = doc.replace("- one\n", "- one\n- two\n");
        assert_eq!(append(&doc, "Tasks").unwrap(), want);
        // Only inside the code block: there is no such heading.
        assert!(append(&doc, "install deps").is_err());
    }
    // A shorter run, or one with text after it, does not close the block.
    let doc = "# Tasks\n````\n```\n# a\n```` x\n# b\n````\n# Next\n";
    assert_eq!(
        append(doc, "Tasks").unwrap(),
        "# Tasks\n````\n```\n# a\n```` x\n# b\n````\n- two\n# Next\n"
    );
    // A block that starts right behind a list marker ends where it is closed,
    // or with its list item.
    for doc in [
        "- ```bash\n  npm i\n  ```\n\n# Tasks\n- one\n\n# Next\n",
        "1. ```\n   npm i\n   ```\n# Tasks\n- one\n\n# Next\n",
        "- ```\n  never closed\n\n# Tasks\n- one\n\n# Next\n",
        "# Tasks\n- ```\n  x\n  ```\n- one\n\n# Next\n",
    ] {
        let want = doc.replace("- one\n", "- one\n- two\n");
        assert_eq!(append(doc, "Tasks").unwrap(), want);
    }
    let doc = "---\n# Tasks\nkey: v\n---\nintro\n# Tasks\n- one\n";
    assert_eq!(append(doc, "Tasks").unwrap(), format!("{doc}- two\n"));
}

#[test]
fn content_is_written_as_given() {
    let (_d, root) = vault();
    fs::write(root.join("Log.md"), "").unwrap();
    for _ in 0..2 {
        run(&root, &["append", "path=Log.md", "content=line\n", "raw"]).unwrap();
    }
    let log = || fs::read_to_string(root.join("Log.md")).unwrap();
    assert_eq!(log(), "line\nline\n");

    let said = "content=\"Hello\" she said \"bye\"";
    run(&root, &["append", "path=Log.md", said]).unwrap();
    assert!(log().ends_with("\n\"Hello\" she said \"bye\"\n"));
    run(&root, &["append", "path=Log.md", "content=\"hi there\""]).unwrap();
    assert!(log().ends_with("\nhi there\n"));
}

#[test]
fn rename_and_move_rewrite_links() {
    let (_d, root) = vault();
    let r = run(&root, &["rename", "path=Notes/Todo.md", "name=Tasks"]).unwrap();
    assert_eq!(
        r.renamed,
        Some(("Notes/Todo.md".into(), "Notes/Tasks.md".into()))
    );
    let idx = fs::read_to_string(root.join("Index.md")).unwrap();
    assert!(
        idx.contains("[[Tasks]]") && !idx.contains("[[Todo]]"),
        "{idx}"
    );
    let r = run(&root, &["move", "path=Notes/Tasks.md", "to=Archive"]).unwrap();
    assert_eq!(
        r.renamed,
        Some(("Notes/Tasks.md".into(), "Archive/Tasks.md".into()))
    );
    assert!(root.join("Archive/Tasks.md").exists());
    assert!(r.refs.contains(&"Index.md".to_string()));
    assert!(run(&root, &["rename", "path=Archive/Tasks.md", "name=../x"]).is_err());
}

#[test]
fn property_set_base_views_and_files() {
    let (_d, root) = vault();
    run(
        &root,
        &[
            "property:set",
            "path=Notes/Todo.md",
            "key=status",
            "value=done",
        ],
    )
    .unwrap();
    assert!(fs::read_to_string(root.join("Notes/Todo.md"))
        .unwrap()
        .contains("status: done\n---"));
    assert!(run(
        &root,
        &["property:set", "path=Board.base", "key=a", "value=b"]
    )
    .is_err());
    let v = run(&root, &["base:views", "file=Board.base"]).unwrap();
    assert_eq!(v.message, "Table\nKanban");
    let f = run(&root, &["files", "ext=md"]).unwrap();
    assert!(f.message.contains("Notes/Todo.md") && !f.message.contains("Board.base"));
    assert!(run(&root, &["files"])
        .unwrap()
        .message
        .contains("Board.base"));
}

#[test]
fn path_escapes_rejected_for_every_verb() {
    let (_d, root) = vault();
    let outside = root.parent().unwrap().join("escape-target.md");
    let _ = fs::remove_file(&outside);
    for bad in [
        "../escape-target.md",
        "/etc/passwd",
        "Notes/../../escape-target.md",
    ] {
        let p = format!("path={bad}");
        for args in [
            vec!["create", p.as_str()],
            vec!["append", p.as_str(), "content=x"],
            vec!["prepend", p.as_str(), "content=x"],
            vec!["rename", p.as_str(), "name=y"],
            vec!["move", p.as_str(), "to=Archive"],
            vec!["property:set", p.as_str(), "key=k", "value=v"],
        ] {
            assert!(run(&root, &args).is_err(), "{args:?} must be rejected");
        }
        assert!(run(&root, &["base:views", &format!("file={bad}")]).is_err());
    }
    // Moving a vault file OUT of the vault is rejected too.
    assert!(run(&root, &["move", "path=Index.md", "to=../escape-target.md"]).is_err());
    assert!(!outside.exists());
}
