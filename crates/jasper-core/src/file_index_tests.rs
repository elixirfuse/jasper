use super::*;
use std::cell::Cell;
use std::fs;

fn vault() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("Notes")).unwrap();
    fs::write(dir.path().join("Notes/A.md"), "a").unwrap();
    fs::write(dir.path().join("pic.png"), "x").unwrap();
    dir
}

#[test]
fn caches_after_first_walk_and_matches_collect_all_files() {
    let v = vault();
    let idx = FileIndex::new();
    let walks = Cell::new(0);
    let walk = |r: &Path| {
        walks.set(walks.get() + 1);
        crate::vault_io::collect_all_files(r)
    };
    let first = idx.get_with(v.path(), walk);
    let second = idx.get_with(v.path(), walk);
    assert_eq!(walks.get(), 1);
    assert_eq!(*first, crate::vault_io::collect_all_files(v.path()));
    assert!(Arc::ptr_eq(&first, &second));
}

#[test]
fn different_root_never_served_stale_list() {
    let a = vault();
    let b = tempfile::tempdir().unwrap();
    fs::write(b.path().join("Only.md"), "").unwrap();
    let idx = FileIndex::new();
    idx.get(a.path());
    assert_eq!(*idx.get(b.path()), vec!["Only.md".to_string()]);
}

#[test]
fn invalidate_forces_rewalk_and_sees_new_file() {
    let v = vault();
    let idx = FileIndex::new();
    idx.get(v.path());
    fs::write(v.path().join("New.md"), "").unwrap();
    idx.invalidate();
    assert!(idx.get(v.path()).iter().any(|p| p == "New.md"));
}

#[test]
fn walk_racing_an_invalidation_is_not_cached() {
    let v = vault();
    let idx = FileIndex::new();
    // The invalidation lands while the walk is "in flight".
    idx.get_with(v.path(), |r| {
        idx.invalidate();
        crate::vault_io::collect_all_files(r)
    });
    let walks = Cell::new(0);
    idx.get_with(v.path(), |r| {
        walks.set(1);
        crate::vault_io::collect_all_files(r)
    });
    assert_eq!(walks.get(), 1, "stale walk result must not be cached");
}

fn is_cached(idx: &FileIndex, root: &Path) -> bool {
    let hit = Cell::new(true);
    idx.get_with(root, |r| {
        hit.set(false);
        crate::vault_io::collect_all_files(r)
    });
    hit.get()
}

#[test]
fn content_edit_of_known_file_keeps_cache() {
    let v = vault();
    let idx = FileIndex::new();
    idx.get(v.path());
    idx.apply_batch(v.path(), [("modified", "Notes/A.md")]);
    assert!(is_cached(&idx, v.path()));
}

#[test]
fn hidden_path_churn_keeps_cache() {
    let v = vault();
    let idx = FileIndex::new();
    idx.get(v.path());
    idx.apply_batch(
        v.path(),
        [("created", ".git/index"), ("removed", "x/.obsidian/a")],
    );
    assert!(is_cached(&idx, v.path()));
}

#[test]
fn create_remove_rename_and_unknown_modified_invalidate() {
    let v = vault();
    for batch in [
        ("created", "B.md"),
        ("removed", "pic.png"),
        ("renamed", "Notes/A.md"),
        ("other", "Notes/A.md"),
        // Reported as a modification but not a listed file: a create.
        ("modified", "Unlisted.md"),
    ] {
        let idx = FileIndex::new();
        idx.get(v.path());
        idx.apply_batch(v.path(), [batch]);
        assert!(!is_cached(&idx, v.path()), "{batch:?} must invalidate");
    }
}

#[test]
fn modified_on_deleted_file_invalidates() {
    let v = vault();
    let idx = FileIndex::new();
    idx.get(v.path());
    fs::remove_file(v.path().join("pic.png")).unwrap();
    idx.apply_batch(v.path(), [("modified", "pic.png")]);
    assert!(!idx.get(v.path()).iter().any(|p| p == "pic.png"));
}

#[test]
fn batch_racing_a_walk_with_nothing_cached_is_not_cached() {
    let v = vault();
    let idx = FileIndex::new();
    // Cold index: a create lands while the first walk is in flight.
    idx.get_with(v.path(), |r| {
        let list = crate::vault_io::collect_all_files(r);
        fs::write(r.join("New.md"), "").unwrap();
        idx.apply_batch(r, [("created", "New.md")]);
        list
    });
    assert!(
        idx.get(v.path()).iter().any(|p| p == "New.md"),
        "a walk that raced a create must not be cached"
    );
}

#[test]
fn hidden_batch_with_nothing_cached_keeps_the_walk() {
    let v = vault();
    let idx = FileIndex::new();
    idx.get_with(v.path(), |r| {
        idx.apply_batch(r, [("modified", ".jasper/workspace.json")]);
        crate::vault_io::collect_all_files(r)
    });
    let walks = Cell::new(0);
    idx.get_with(v.path(), |r| {
        walks.set(1);
        crate::vault_io::collect_all_files(r)
    });
    assert_eq!(walks.get(), 0, "dot-path churn must not discard the walk");
}
