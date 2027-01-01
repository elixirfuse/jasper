use super::*;
use std::fs;

/// Vault with `n` notes; every note links to `note0`, so `note0` has n-1
/// backlinks once the link maps are recomputed.
fn vault(n: usize) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for i in 0..n {
        fs::write(root.join(format!("note{i}.md")), "see [[note0]] #t\n").unwrap();
    }
    (dir, root)
}

/// note0's backlinks as a sorted (source, line) list: order-independent.
fn hits(c: &MetadataCache) -> Vec<(String, usize)> {
    let mut v: Vec<_> = c
        .backlinks("note0.md")
        .into_iter()
        .map(|h| (h.source_path, h.line_no))
        .collect();
    v.sort();
    v
}

fn collect(
    root: &Path,
    generation: u64,
    cache: &RwLock<MetadataCache>,
    status: &IndexStatus,
) -> (BuildOutcome, Vec<IndexEvent>) {
    let mut events = Vec::new();
    let out = run_build(root, generation, cache, status, |e| events.push(e));
    (out, events)
}

#[test]
fn build_emits_progress_then_ready_and_fills_cache() {
    let total = 2 * CHUNK + 6;
    let (_d, root) = vault(total);
    let cache = RwLock::new(MetadataCache::default());
    let status = IndexStatus::default();
    let g = status.begin();
    assert!(status.is_indexing(), "a begun generation is indexing");

    let (out, events) = collect(&root, g, &cache, &status);

    assert_eq!(out, BuildOutcome::Ready { files: total });
    assert!(!status.is_indexing());
    assert!(matches!(
        events.first(),
        Some(IndexEvent::Progress(p)) if p.done == 0 && p.total == total && p.indexing && p.generation == g
    ));
    assert!(matches!(
        events.last(),
        Some(IndexEvent::Ready(p)) if p.done == total && p.total == total && !p.indexing && p.generation == g
    ));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, IndexEvent::Ready(_)))
            .count(),
        1
    );
    let c = cache.read().unwrap();
    assert_eq!(c.files.len(), total);
    // Link maps were recomputed at the end: same answer as a full sync build.
    let full = MetadataCache::build(&root).unwrap();
    assert_eq!(hits(&c), hits(&full));
    assert!(c.backlinks("note0.md").len() >= total - 1);
    let p = status.progress();
    assert_eq!((p.done, p.total, p.indexing), (total, total, false));
}

#[test]
fn stale_generation_is_discarded_before_writing() {
    let (_d, root) = vault(5);
    let cache = RwLock::new(MetadataCache::default());
    let status = IndexStatus::default();
    let old = status.begin();
    let new = status.begin(); // vault switched before the old build ran
    let (out, events) = collect(&root, old, &cache, &status);
    assert_eq!(out, BuildOutcome::Stale);
    assert!(events.is_empty());
    assert!(cache.read().unwrap().files.is_empty());
    assert!(status.is_indexing(), "the NEW generation is still pending");
    assert_eq!(status.progress().generation, new);
}

#[test]
fn vault_switch_mid_build_stops_writes_and_never_reports_ready() {
    let (_d, root) = vault(40);
    let cache = RwLock::new(MetadataCache::default());
    let status = IndexStatus::default();
    let g = status.begin();
    let mut events = Vec::new();
    // The first Progress event fires before any chunk is written: switching
    // the vault there must leave the cache untouched.
    let out = run_build(&root, g, &cache, &status, |e| {
        if events.is_empty() {
            status.begin();
        }
        events.push(e);
    });
    assert_eq!(out, BuildOutcome::Stale);
    assert!(cache.read().unwrap().files.is_empty());
    assert!(!events.iter().any(|e| matches!(e, IndexEvent::Ready(_))));
}

#[test]
fn cancel_mid_build_is_stale_and_leaves_status_ready() {
    let (_d, root) = vault(3);
    let cache = RwLock::new(MetadataCache::default());
    let status = IndexStatus::default();
    let g = status.begin();
    let out = run_build(&root, g, &cache, &status, |_| status.cancel());
    assert_eq!(out, BuildOutcome::Stale);
    assert!(!status.is_indexing(), "no vault open = nothing to index");
}

#[test]
fn late_mark_ready_cannot_roll_back_a_cancel() {
    let status = IndexStatus::default();
    let g = status.begin();
    status.cancel();
    status.mark_ready(g); // old build finishing after the close
    assert!(!status.is_indexing());
    let g2 = status.begin();
    status.mark_ready(g); // an even older generation finishing late
    assert!(
        status.is_indexing(),
        "g2 is not done just because g finished"
    );
    status.mark_ready(g2);
    assert!(!status.is_indexing());
}

#[test]
fn concurrent_watcher_writes_during_build_are_not_lost() {
    let (_d, root) = vault(10);
    let cache = RwLock::new(MetadataCache::default());
    let status = IndexStatus::default();
    let g = status.begin();
    let mut first = true;
    // Between the walk and the first chunk: create a file the walk did not
    // see (watcher indexes it) and delete one the walk did see.
    let out = run_build(&root, g, &cache, &status, |_| {
        if !first {
            return;
        }
        first = false;
        fs::write(root.join("late.md"), "late [[note0]]").unwrap();
        fs::remove_file(root.join("note9.md")).unwrap();
        let mut c = cache.write().unwrap();
        c.index_path(&root, "late.md").unwrap();
        c.remove_path("note9.md");
    });
    assert_eq!(out, BuildOutcome::Ready { files: 10 });
    let c = cache.read().unwrap();
    assert!(c.files.contains_key("late.md"), "watcher-indexed file kept");
    assert!(
        !c.files.contains_key("note9.md"),
        "deleted file not resurrected"
    );
    // Same link maps as a full sync build of the final on-disk state.
    let full = MetadataCache::build(&root).unwrap();
    assert_eq!(hits(&c), hits(&full));
    assert_eq!(c.files.len(), full.files.len());
}

#[test]
fn empty_vault_is_ready_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let cache = RwLock::new(MetadataCache::default());
    let status = IndexStatus::default();
    let g = status.begin();
    let (out, events) = collect(&root, g, &cache, &status);
    assert_eq!(out, BuildOutcome::Ready { files: 0 });
    assert!(!status.is_indexing());
    assert!(matches!(events.last(), Some(IndexEvent::Ready(p)) if p.total == 0));
}
