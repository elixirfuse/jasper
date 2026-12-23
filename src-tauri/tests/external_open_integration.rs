// "Open file from outside the vault" + OS file-association routing: path
// validation, registered-vs-temporary vault planning, temporary registry
// lifecycle helpers, and the window-targeted delivery queue. Real on-disk
// tempfile fixtures; the Tauri glue (commands/external_open.rs) only wires
// these pure pieces to AppState/emit and is exercised manually.

use std::fs;
use std::path::{Path, PathBuf};

use jasper_lib::external_open::{
    arg_to_path, openable_files_from_args, plan_external_open, route_files, validate_openable_file,
    ExternalOpenPlan, ExternalOpenQueue, Guards, PlanError,
};
use jasper_lib::{prune_temporary, upsert_temporary_vault, upsert_vault_by_path, GlobalConfig};

fn counter_gen() -> impl Fn() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    let n = AtomicU64::new(0);
    move || format!("id{:016x}", n.fetch_add(1, Ordering::Relaxed))
}

fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap()
}

fn touch(p: &Path) -> PathBuf {
    if let Some(d) = p.parent() {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(p, "# hi\n").unwrap();
    canon(p)
}

fn register(cfg: &mut GlobalConfig, dir: &Path) -> String {
    upsert_vault_by_path(cfg, &canon(dir).to_string_lossy(), counter_gen())
}

#[test]
fn validate_accepts_only_existing_regular_files_with_known_extensions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for name in ["a.md", "b.MARKDOWN", "c.base", "d.Canvas"] {
        assert!(
            validate_openable_file(&touch(&root.join(name))).is_some(),
            "{name}"
        );
    }
    touch(&root.join("e.txt"));
    assert!(
        validate_openable_file(&root.join("e.txt")).is_none(),
        "wrong ext"
    );
    assert!(
        validate_openable_file(&root.join("missing.md")).is_none(),
        "missing"
    );
    fs::create_dir(root.join("folder.md")).unwrap();
    assert!(
        validate_openable_file(&root.join("folder.md")).is_none(),
        "dir"
    );
    // Result is canonical.
    assert_eq!(
        validate_openable_file(&root.join("a.md")),
        Some(canon(&root.join("a.md")))
    );
}

#[cfg(unix)]
#[test]
fn validate_checks_extension_of_symlink_target() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    touch(&root.join("secret.txt"));
    std::os::unix::fs::symlink(root.join("secret.txt"), root.join("looks.md")).unwrap();
    assert!(validate_openable_file(&root.join("looks.md")).is_none());
}

#[test]
fn arg_to_path_handles_urls_flags_and_relative_paths() {
    let dir = tempfile::tempdir().unwrap();
    let f = touch(&dir.path().join("n.md"));
    let url = tauri::Url::from_file_path(&f).unwrap().to_string();
    // `f` is canonical: on Windows that adds a verbatim prefix a URL drops.
    assert_eq!(arg_to_path(&url, None).map(|p| canon(&p)), Some(f.clone()));
    assert_eq!(arg_to_path("https://example.com/x.md", None), None);
    assert_eq!(arg_to_path("jasper://open?file=x.md", None), None);
    assert_eq!(arg_to_path("-psn_0_1234", None), None);
    assert_eq!(arg_to_path("", None), None);
    assert_eq!(arg_to_path("n.md", None), None, "relative needs a cwd");
    assert_eq!(
        arg_to_path("n.md", Some(dir.path())),
        Some(dir.path().join("n.md"))
    );

    let argv = vec![
        "/bin/jasper".to_string(),
        "n.md".to_string(),
        "file=x.md".to_string(),
        "nope.txt".to_string(),
    ];
    assert_eq!(openable_files_from_args(&argv, Some(dir.path())), vec![f]);
}

#[test]
fn plan_routes_file_inside_registered_vault_directly() {
    let dir = tempfile::tempdir().unwrap();
    let vault = dir.path().join("vault");
    let f = touch(&vault.join("sub/Deep Note.md"));
    let mut cfg = GlobalConfig::default();
    let id = register(&mut cfg, &vault);
    assert_eq!(
        plan_external_open(&cfg, &f, &Guards::default()),
        Ok(ExternalOpenPlan::Registered {
            vault_id: id,
            rel_path: "sub/Deep Note.md".into()
        })
    );
}

#[test]
fn plan_uses_parent_as_temporary_vault_outside_all_vaults() {
    let dir = tempfile::tempdir().unwrap();
    let vault = dir.path().join("vault");
    fs::create_dir_all(&vault).unwrap();
    let f = touch(&dir.path().join("elsewhere/x.md"));
    let mut cfg = GlobalConfig::default();
    register(&mut cfg, &vault);
    assert_eq!(
        plan_external_open(&cfg, &f, &Guards::default()),
        Ok(ExternalOpenPlan::Temporary {
            parent: canon(&dir.path().join("elsewhere")),
            rel_path: "x.md".into()
        })
    );
}

#[test]
fn plan_refuses_parent_containing_a_registered_vault() {
    let dir = tempfile::tempdir().unwrap();
    let vault = dir.path().join("vault");
    fs::create_dir_all(&vault).unwrap();
    let f = touch(&dir.path().join("x.md"));
    let mut cfg = GlobalConfig::default();
    register(&mut cfg, &vault);
    assert!(matches!(
        plan_external_open(&cfg, &f, &Guards::default()),
        Err(PlanError::ContainsVault(_))
    ));
}

#[test]
fn plan_refuses_home_install_dir_and_filesystem_root() {
    let dir = tempfile::tempdir().unwrap();
    let f = touch(&dir.path().join("x.md"));
    let cfg = GlobalConfig::default();
    let home = Guards {
        home: Some(canon(dir.path())),
        install_dir: None,
    };
    assert!(matches!(
        plan_external_open(&cfg, &f, &home),
        Err(PlanError::TooBroad(_))
    ));
    let install = Guards {
        home: None,
        install_dir: Some(canon(dir.path())),
    };
    assert!(matches!(
        plan_external_open(&cfg, &f, &install),
        Err(PlanError::TooBroad(_))
    ));
    // Planning never reads the file, so a root-level path can be checked directly.
    let root_file = if cfg!(windows) {
        PathBuf::from(r"C:\x.md")
    } else {
        PathBuf::from("/x.md")
    };
    assert!(matches!(
        plan_external_open(&cfg, &root_file, &Guards::default()),
        Err(PlanError::TooBroad(_))
    ));
}

#[test]
fn route_registers_temporary_vault_then_reuses_it() {
    let dir = tempfile::tempdir().unwrap();
    let a = touch(&dir.path().join("loose/a.md"));
    let b = touch(&dir.path().join("loose/b.canvas"));
    let mut cfg = GlobalConfig::default();

    let out = route_files(&mut cfg, &[a, b], None, &Guards::default(), counter_gen());
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert!(out.registry_changed);
    assert_eq!(cfg.vaults.len(), 1);
    let (id, entry) = cfg.vaults.iter().next().unwrap();
    assert!(entry.temporary && !entry.open);
    assert_eq!(
        entry.path,
        canon(&dir.path().join("loose")).to_string_lossy()
    );
    let names: Vec<&str> = out.events.iter().map(|(n, _)| *n).collect();
    // One open-vault, then both files (second file reuses the queued vault).
    assert_eq!(
        names,
        ["cli://open-vault", "cli://open-file", "cli://open-file"]
    );
    assert_eq!(out.events[0].1, format!("\"{id}\""));
    assert!(out.events[2].1.contains("\"rel_path\":\"b.canvas\""));
}

#[test]
fn route_into_active_vault_skips_open_vault_and_collects_errors() {
    let dir = tempfile::tempdir().unwrap();
    let vault = dir.path().join("vault");
    let f = touch(&vault.join("n.md"));
    let mut cfg = GlobalConfig::default();
    let id = register(&mut cfg, &vault);
    let bad = touch(&dir.path().join("outside.md")); // parent contains `vault`
    let out = route_files(
        &mut cfg,
        &[f, bad],
        Some(&id),
        &Guards::default(),
        counter_gen(),
    );
    assert_eq!(out.events.len(), 1);
    assert_eq!(out.events[0].0, "cli://open-file");
    assert_eq!(out.errors.len(), 1);
    assert!(!out.registry_changed);
}

#[test]
fn temporary_registry_helpers_never_touch_real_vaults() {
    let mut cfg = GlobalConfig::default();
    let real = upsert_vault_by_path(&mut cfg, "/real", counter_gen());
    // Upserting an existing real path as temporary must not downgrade it.
    assert_eq!(
        upsert_temporary_vault(&mut cfg, "/real", counter_gen()),
        real
    );
    assert!(!cfg.vaults[&real].temporary);
    let temp = upsert_temporary_vault(&mut cfg, "/tmp-ish", || "tempid0000000000".into());
    assert!(cfg.vaults[&temp].temporary);
    assert_eq!(prune_temporary(&mut cfg), vec![temp]);
    assert_eq!(cfg.vaults.len(), 1);
    assert!(cfg.vaults.contains_key(&real));
}

#[test]
fn temporary_flag_is_omitted_from_json_when_false_and_defaults_on_load() {
    let mut cfg = GlobalConfig::default();
    let real = upsert_vault_by_path(&mut cfg, "/real", counter_gen());
    let json = serde_json::to_string(&cfg).unwrap();
    assert!(
        !json.contains("temporary"),
        "ordinary entries serialize unchanged"
    );
    let back: GlobalConfig = serde_json::from_str(&json).unwrap();
    assert!(!back.vaults[&real].temporary);
    let temp = upsert_temporary_vault(&mut cfg, "/t", || "t000000000000000".into());
    let back: GlobalConfig = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
    assert!(back.vaults[&temp].temporary);
}

#[test]
fn queue_holds_events_until_target_window_drains() {
    let mut q = ExternalOpenQueue::default();
    let ev = vec![("cli://open-file", "{}".to_string())];
    assert_eq!(
        q.deliver_or_queue("main", ev.clone()),
        None,
        "not ready: queued"
    );
    assert!(
        q.drain_for("floating-1", "main", |_| true).is_empty(),
        "other windows get nothing"
    );
    assert_eq!(
        q.deliver_or_queue("floating-1", ev.clone()),
        Some(ev.clone()),
        "a drained non-target window is still live for direct delivery"
    );
    assert_eq!(
        q.drain_for("main", "main", |_| true),
        ev,
        "target drains the queue"
    );
    assert_eq!(
        q.deliver_or_queue("main", ev.clone()),
        Some(ev.clone()),
        "ready: emit live"
    );
    q.forget("main");
    assert_eq!(
        q.deliver_or_queue("main", ev),
        None,
        "destroyed window queues again"
    );
}

#[test]
fn queued_events_wait_for_the_window_they_are_for() {
    let mut q = ExternalOpenQueue::default();
    let ev = |p: &str| vec![("cli://deep-link", p.to_string())];
    // Two vaults reopen at launch; `vault-1` boots after `main`.
    q.deliver_or_queue("main", ev("a"));
    q.deliver_or_queue("vault-1", ev("b"));
    q.deliver_or_queue("vault-2", ev("c"));
    let exists = |l: &str| l != "vault-2";
    // `vault-2` was closed before it came up: the primary window gets its event.
    let got = q.drain_for("main", "main", exists);
    assert_eq!(got, [ev("a"), ev("c")].concat());
    assert_eq!(q.drain_for("vault-1", "main", exists), ev("b"));
    assert!(q.drain_for("main", "main", exists).is_empty());
}
