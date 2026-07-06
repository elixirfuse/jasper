// Vault registry integration tests: add/dedup/remove/resolve/prune against a
// real on-disk temp vault, exercising the pure registry helpers that back the
// `add_vault` / `remove_vault` / `open_vault` / startup-reconcile commands.
//
// The Tauri command layer itself needs an `AppHandle` + runtime and is covered
// by the Playwright (headless invoke stub) suite; here we cover the
// filesystem-aware logic that the commands delegate to.

mod common;

use jasper_lib::{
    new_vault_id, prune_missing, remove_vault_id, resolve_vault, upsert_vault_by_path, GlobalConfig,
};

// deterministic id generator for reproducible registry keys in tests
fn counter_gen() -> impl Fn() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    let n = AtomicU64::new(0);
    move || format!("id{:016x}", n.fetch_add(1, Ordering::Relaxed))
}

#[test]
fn upsert_adds_new_vault_with_entry() {
    let (_guard, root) = common::build_vault();
    let canon = root.to_string_lossy().into_owned();
    let mut cfg = GlobalConfig::default();
    let gen = counter_gen();

    let id = upsert_vault_by_path(&mut cfg, &canon, &gen);
    assert_eq!(cfg.vaults.len(), 1);
    let entry = cfg.vaults.get(&id).expect("entry present");
    assert_eq!(entry.path, canon);
    assert!(!entry.open, "newly-added vault must start closed");
    assert!(entry.ts > 0);
}

#[test]
fn upsert_dedups_by_canonical_path() {
    let (_guard, root) = common::build_vault();
    let canon = root.to_string_lossy().into_owned();
    let mut cfg = GlobalConfig::default();
    let gen = counter_gen();

    let id1 = upsert_vault_by_path(&mut cfg, &canon, &gen);
    let id2 = upsert_vault_by_path(&mut cfg, &canon, &gen);

    assert_eq!(id1, id2, "second add of same path must reuse the id");
    assert_eq!(cfg.vaults.len(), 1, "no duplicate entry created");
}

#[test]
fn upsert_distinct_paths_get_distinct_ids() {
    let (_guard_a, root_a) = common::build_vault();
    let (_guard_b, root_b) = common::build_vault();
    let path_a = root_a.to_string_lossy().into_owned();
    let path_b = root_b.to_string_lossy().into_owned();
    let mut cfg = GlobalConfig::default();
    let gen = counter_gen();

    let id_a = upsert_vault_by_path(&mut cfg, &path_a, &gen);
    let id_b = upsert_vault_by_path(&mut cfg, &path_b, &gen);
    assert_ne!(id_a, id_b);
    assert_eq!(cfg.vaults.len(), 2);
}

#[test]
fn remove_drops_closed_vault() {
    let (_guard, root) = common::build_vault();
    let canon = root.to_string_lossy().into_owned();
    let mut cfg = GlobalConfig::default();
    let id = upsert_vault_by_path(&mut cfg, &canon, counter_gen());

    assert!(remove_vault_id(&mut cfg, &id), "closed vault should remove");
    assert!(cfg.vaults.is_empty());
}

#[test]
fn remove_refused_when_open() {
    let (_guard, root) = common::build_vault();
    let canon = root.to_string_lossy().into_owned();
    let mut cfg = GlobalConfig::default();
    let id = upsert_vault_by_path(&mut cfg, &canon, counter_gen());

    // simulate the open_vault flag flip
    cfg.vaults.get_mut(&id).unwrap().open = true;

    assert!(
        !remove_vault_id(&mut cfg, &id),
        "open vault must not be removable"
    );
    assert!(cfg.vaults.contains_key(&id), "entry still present");
}

#[test]
fn remove_absent_id_is_false_no_panic() {
    let mut cfg = GlobalConfig::default();
    assert!(!remove_vault_id(&mut cfg, "nope"));
}

#[test]
fn resolve_by_id_and_by_path() {
    let (_guard, root) = common::build_vault();
    let canon = root.to_string_lossy().into_owned();
    let mut cfg = GlobalConfig::default();
    let id = upsert_vault_by_path(&mut cfg, &canon, counter_gen());

    // by id
    let (rid, entry) = resolve_vault(&cfg, &id).expect("resolve by id");
    assert_eq!(rid, id);
    assert_eq!(entry.path, canon);

    // by exact path
    let (rid2, _) = resolve_vault(&cfg, &canon).expect("resolve by path");
    assert_eq!(rid2, id);

    // unknown
    assert!(resolve_vault(&cfg, "/does/not/exist").is_none());
}

#[test]
fn prune_drops_missing_paths_keeps_existing() {
    let (_guard, live_root) = common::build_vault();
    let live = live_root.to_string_lossy().into_owned();
    // Create a temp dir, insert its canonical path, then delete the dir.
    // The parent still exists (temp dir itself), so prune_missing must
    // detect it as genuinely gone.
    let ghost_dir = live_root.join("ghost-vault");
    std::fs::create_dir_all(&ghost_dir).unwrap();
    let ghost_canonical = ghost_dir.canonicalize().unwrap();
    let ghost = ghost_canonical.to_string_lossy().into_owned();
    std::fs::remove_dir_all(&ghost_dir).unwrap();

    let mut cfg = GlobalConfig::default();
    let gen = counter_gen();
    let live_id = upsert_vault_by_path(&mut cfg, &live, &gen);
    cfg.vaults.insert(
        new_vault_id(),
        jasper_lib::VaultEntry {
            path: ghost,
            ts: 1,
            open: false,
        },
    );
    assert_eq!(cfg.vaults.len(), 2);

    let pruned = prune_missing(&mut cfg);
    assert_eq!(pruned.len(), 1, "exactly the ghost path pruned");
    assert!(cfg.vaults.contains_key(&live_id), "live vault retained");
    assert_eq!(cfg.vaults.len(), 1);
}

#[test]
fn prune_drops_empty_path_entries() {
    let mut cfg = GlobalConfig::default();
    cfg.vaults.insert(
        "emptyid".to_owned(),
        jasper_lib::VaultEntry {
            path: String::new(),
            ts: 0,
            open: false,
        },
    );
    let pruned = prune_missing(&mut cfg);
    assert_eq!(pruned, vec!["emptyid".to_owned()]);
    assert!(cfg.vaults.is_empty());
}
