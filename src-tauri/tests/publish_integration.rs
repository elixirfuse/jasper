mod common;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use jasper_lib::cli::ops::{parse_op, VaultOp};
use jasper_lib::publish::manifest::read_snapshot;
use jasper_lib::publish::{
    apply_publish_changes, compare_published_file, evaluate_publish_flag, find_linked_files,
    load_publish_config, save_publish_config, scan_changes, start_preview, validate_output_dir,
    ChangeAction, CompareResult, PublishConfig, PublishSite, SiteOptions, MAX_PUBLISH_FILE_SIZE,
};
use jasper_lib::MetadataCache;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn make_site(included: Vec<&str>, excluded: Vec<&str>) -> PublishSite {
    PublishSite {
        id: "site-int".into(),
        slug: "docs-int".into(),
        name: "Integration Docs".into(),
        base_url: "https://docs.example.com".into(),
        options: SiteOptions {
            site_name: "Integration Docs".into(),
            index_file: "Notes/Welcome.md".into(),
            navigation_hidden_items: vec!["Secret.md".into()],
            navigation_order: vec!["Notes".into(), "root.md".into()],
            ..SiteOptions::default()
        },
        included_folders: included.into_iter().map(String::from).collect(),
        excluded_folders: excluded.into_iter().map(String::from).collect(),
    }
}

#[test]
fn publish_end_to_end_pipeline() {
    let (_guard, vault) = common::build_vault();
    let out_tmp = tempfile::tempdir().unwrap();
    let out = out_tmp.path().canonicalize().unwrap();

    // Add extra notes & image asset for linked-file discovery and XSS check
    std::fs::write(vault.join("Ideas.md"), "# Ideas\nBack to [[Welcome]].").unwrap();
    std::fs::write(
        vault.join("Notes/Welcome.md"),
        "# Welcome\n\nSome text [[Ideas]] and ![[pic.png]] and <script>evil()</script>",
    )
    .unwrap();
    std::fs::write(vault.join("pic.png"), b"PNG").unwrap();
    std::fs::write(vault.join("Secret.md"), "Keep hidden from nav").unwrap();
    std::fs::write(
        vault.join("Draft.md"),
        "---\npublish: false\n---\nNever publish",
    )
    .unwrap();

    // Config save + load + output validation
    let site = make_site(vec!["Notes"], vec!["Private"]);
    let cfg = PublishConfig {
        active_site_id: Some(site.id.clone()),
        sites: vec![site.clone()],
    };
    save_publish_config(&vault, &cfg).unwrap();
    assert_eq!(load_publish_config(&vault).sites[0].slug, "docs-int");
    assert!(validate_output_dir(&vault, &out).is_ok());
    assert!(validate_output_dir(&vault, &vault).is_err());

    // Flag precedence check
    let mut fm_true = HashMap::new();
    fm_true.insert("publish".into(), "yes".into());
    assert_eq!(
        evaluate_publish_flag(
            "Private/Override.md",
            Some(&fm_true),
            &site.included_folders,
            &site.excluded_folders
        ),
        Some(true)
    );

    // Scan + Add Linked
    let cache = MetadataCache::build(&vault).unwrap();
    let scan = scan_changes(&vault, &out, &site, &cache).unwrap();
    assert!(!scan.items.iter().any(|i| i.path == "Draft.md"));
    assert!(!scan.items.iter().any(|i| i.path == ".hidden/secret.md"));

    let linked = find_linked_files(&["Notes/Welcome.md".into()], &scan.items, &cache);
    assert!(linked.contains(&"Ideas.md".to_owned()));
    assert!(linked.contains(&"pic.png".to_owned()));

    // Apply initial publish
    let cancel = AtomicBool::new(false);
    let actions = vec![
        ChangeAction {
            path: "Notes/Welcome.md".into(),
            action: "publish".into(),
        },
        ChangeAction {
            path: "Ideas.md".into(),
            action: "publish".into(),
        },
        ChangeAction {
            path: "pic.png".into(),
            action: "publish".into(),
        },
        ChangeAction {
            path: "Secret.md".into(),
            action: "publish".into(),
        },
    ];
    let summary =
        apply_publish_changes(&vault, &out, &site, &cache, &actions, &cancel, |_| {}).unwrap();
    assert_eq!(summary.published, 4);
    assert!(out.join("index.html").is_file());
    assert!(out.join("Notes/Welcome.html").is_file());
    assert!(out.join("Ideas.html").is_file());
    assert!(out.join("pic.png").is_file());
    assert!(out.join("assets/site-data.json").is_file());
    assert!(out.join("assets/search-index.json").is_file());
    assert!(out.join("robots.txt").is_file());
    assert!(out.join("sitemap.xml").is_file());

    let welcome_html = std::fs::read_to_string(out.join("Notes/Welcome.html")).unwrap();
    assert!(!welcome_html.contains("<script>"));
    assert!(welcome_html.contains("../Ideas.html"));
    assert!(welcome_html.contains("../pic.png"));

    // Modify local file -> changed detected -> compare works -> snapshot restore works
    std::fs::write(vault.join("Ideas.md"), "# Ideas\nEdited locally").unwrap();
    let scan2 = scan_changes(&vault, &out, &site, &cache).unwrap();
    let ideas_item = scan2.items.iter().find(|i| i.path == "Ideas.md").unwrap();
    assert_eq!(ideas_item.status, "changed");

    match compare_published_file(&vault, &out, "Ideas.md").unwrap() {
        CompareResult::Text { lines, .. } => {
            assert!(lines
                .iter()
                .any(|l| l.kind == "add" && l.text == "Edited locally"));
        }
        _ => panic!("expected text diff"),
    }
    let live_bytes = read_snapshot(&out, "Ideas.md", MAX_PUBLISH_FILE_SIZE).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&live_bytes),
        "# Ideas\nBack to [[Welcome]]."
    );

    // Unpublish Secret.md
    let del = apply_publish_changes(
        &vault,
        &out,
        &site,
        &cache,
        &[ChangeAction {
            path: "Secret.md".into(),
            action: "delete".into(),
        }],
        &cancel,
        |_| {},
    )
    .unwrap();
    assert_eq!(del.deleted, 1);
    assert!(!out.join("Secret.html").exists());
}

#[tokio::test]
async fn preview_server_serves_built_site_and_blocks_traversal() {
    let (_guard, vault) = common::build_vault();
    let out_tmp = tempfile::tempdir().unwrap();
    let out = out_tmp.path().canonicalize().unwrap();
    let site = make_site(vec![], vec![]);
    let cache = MetadataCache::build(&vault).unwrap();
    let cancel = AtomicBool::new(false);

    apply_publish_changes(
        &vault,
        &out,
        &site,
        &cache,
        &[ChangeAction {
            path: "Notes/Welcome.md".into(),
            action: "publish".into(),
        }],
        &cancel,
        |_| {},
    )
    .unwrap();

    let handle = start_preview(site.id.clone(), out.clone()).await.unwrap();
    let addr = format!("127.0.0.1:{}", handle.port);

    let mut sock = tokio::net::TcpStream::connect(&addr).await.unwrap();
    sock.write_all(b"GET /index.html HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut body = String::new();
    sock.read_to_string(&mut body).await.unwrap();
    assert!(body.starts_with("HTTP/1.1 200 OK"));
    assert!(body.contains("Integration Docs"));

    let mut bad = tokio::net::TcpStream::connect(&addr).await.unwrap();
    bad.write_all(b"GET /../etc/passwd HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut bad_resp = String::new();
    bad.read_to_string(&mut bad_resp).await.unwrap();
    assert!(bad_resp.starts_with("HTTP/1.1 403"));
    handle.stop();
}

#[test]
fn cli_publish_verbs_parse_correctly() {
    assert_eq!(
        parse_op(&["publish:site".into()]),
        Some(VaultOp::PublishSite)
    );
    assert_eq!(
        parse_op(&["publish:status".into(), "changed".into(), "total".into()]),
        Some(VaultOp::PublishStatus {
            new: false,
            changed: true,
            deleted: false,
            total: true
        })
    );
    assert_eq!(
        parse_op(&["publish:list".into(), "total".into()]),
        Some(VaultOp::PublishList { total: true })
    );
    assert_eq!(
        parse_op(&["publish:add".into(), "changed".into()]),
        Some(VaultOp::PublishAdd {
            file: None,
            path: None,
            changed: true
        })
    );
    assert_eq!(
        parse_op(&["publish:remove".into(), "path=Notes/A.md".into()]),
        Some(VaultOp::PublishRemove {
            file: None,
            path: Some("Notes/A.md".into())
        })
    );
    assert_eq!(
        parse_op(&["publish:open".into(), "file=Welcome".into()]),
        Some(VaultOp::PublishOpen {
            file: Some("Welcome".into()),
            path: None
        })
    );
}
