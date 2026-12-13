use super::*;

#[test]
fn read_or_build_warms_empty_cache_under_read_path() {
    // F10: with_cache_read serves reads under a shared guard but must still
    // lazily build a cold (empty) cache via the double-checked write path.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("A.md"), "see [[B]]\n").unwrap();
    std::fs::write(root.join("B.md"), "hi\n").unwrap();

    let cache = RwLock::new(metadata::MetadataCache::default());
    assert!(cache.read().unwrap().files.is_empty());
    // No background build was started: the cache is cold.
    let index = crate::indexer::IndexStatus::default();

    // First read on an empty cache builds it under the read path.
    let n = read_or_build_cache(&cache, &root, &index, |c| Ok(c.files.len())).unwrap();
    assert_eq!(n, 2, "read path should have built the 2-file cache");
    assert!(
        !cache.read().unwrap().files.is_empty(),
        "cache stays warm after the lazy build"
    );

    // Second read hits the fast path (already warm) and resolves links.
    let has_bl = read_or_build_cache(&cache, &root, &index, |c| {
        Ok(c.backlinks("B.md").iter().any(|b| b.source_path == "A.md"))
    })
    .unwrap();
    assert!(has_bl, "warm cache resolves the A->B backlink");
}

#[test]
fn read_while_indexing_serves_partial_without_building() {
    // Background build in flight: an empty cache is returned as-is
    // (partial result) instead of a duplicate sync build.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("A.md"), "see [[B]]\n").unwrap();
    std::fs::write(root.join("B.md"), "hi\n").unwrap();

    let cache = RwLock::new(metadata::MetadataCache::default());
    let index = crate::indexer::IndexStatus::default();
    index.begin();
    let n = read_or_build_cache(&cache, &root, &index, |c| Ok(c.backlinks("B.md").len())).unwrap();
    assert_eq!(n, 0, "no backlinks yet while indexing");
    assert!(
        cache.read().unwrap().files.is_empty(),
        "reader must not build the cache while the background build runs"
    );
}

#[test]
fn a_vault_with_no_notes_is_not_walked_again_on_every_cache_read() {
    // "Empty cache" used to mean "not built yet". A vault with no
    // indexable notes stays empty after its build, so every backlinks,
    // tags, graph or properties read walked the whole vault again, under
    // the cache write lock.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("image.png"), [0u8; 4]).unwrap();
    let session = VaultSession::new("main", Default::default());
    let generation = session.index.begin();
    session.publish_identity(crate::VaultIdentity {
        root: root.clone(),
        token: "tok".into(),
        id: "v".into(),
        case_insensitive: false,
    });
    let outcome =
        crate::indexer::run_build(&root, generation, &session.cache, &session.index, |_| {});
    assert_eq!(outcome, crate::indexer::BuildOutcome::Ready { files: 0 });
    assert_eq!(with_cache_read(&session, |c| Ok(c.files.len())).unwrap(), 0);

    // No watcher in this test: a note that appears on disk now can only
    // reach the cache through another full walk.
    std::fs::write(root.join("New.md"), "x\n").unwrap();
    assert_eq!(
        with_cache_read(&session, |c| Ok(c.files.len())).unwrap(),
        0,
        "a read walked the vault again"
    );
    assert_eq!(
        with_cache(&session, |c| Ok(c.files.len())).unwrap(),
        0,
        "a write-guard access walked the vault again"
    );
}

#[test]
fn jasper_flushes_keep_the_cached_file_list() {
    // A `.jasper/*` flush (workspace.json on every tab switch) must not
    // drop the file list, or the next render walks the whole vault.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("A.md"), "a\n").unwrap();
    let session = VaultSession::new("main", Default::default());
    session.publish_identity(crate::VaultIdentity {
        root: root.clone(),
        token: "tok".into(),
        id: "v".into(),
        case_insensitive: false,
    });
    *session.mutator.lock().unwrap() = Some(crate::FsioWorker::spawn());
    let warm = session.file_index.get(&root);

    flush_vault_config(&session).unwrap();
    flush_hotkeys(&session).unwrap();
    flush_workspace(&session).unwrap();
    flush_types_config(&session).unwrap();
    assert!(root.join(".jasper/workspace.json").is_file());

    let after = session.file_index.get_with(&root, |_| {
        panic!("a .jasper flush invalidated the file index")
    });
    assert!(Arc::ptr_eq(&warm, &after));
}

#[test]
fn post_write_reindex_skips_a_vault_the_window_has_left() {
    // Commands run off the main thread: the window can switch vaults while
    // a write waits in the queue. The reindex after it must not put the
    // old vault's note into the new vault's cache.
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a_root, b_root) = (
        a.path().canonicalize().unwrap(),
        b.path().canonicalize().unwrap(),
    );
    std::fs::write(a_root.join("Note.md"), "[[Elsewhere]]\n").unwrap();
    let identity = |root: &Path, id: &str| crate::VaultIdentity {
        root: root.to_path_buf(),
        token: "tok".into(),
        id: id.into(),
        case_insensitive: false,
    };
    let session = VaultSession::new("main", Default::default());
    session.index.begin();
    session.publish_identity(identity(&a_root, "a"));
    let stamp = VaultStamp::capture(&session).unwrap();

    // The window closes A and opens B (same order as the real switch).
    session.clear_identity();
    session.index.cancel();
    session.index.begin();
    *session.cache.write().unwrap() = metadata::MetadataCache::default();
    session.publish_identity(identity(&b_root, "b"));

    crate::commands::fs::reindex_written(&session, &stamp, "Note.md");
    assert!(
        session.cache.read().unwrap().files.is_empty(),
        "vault A's note was indexed into vault B's cache"
    );
    // A snapshot taken with this stamp still goes to A's history.
    assert_eq!(
        (stamp.id.as_str(), stamp.root.as_path()),
        ("a", a_root.as_path())
    );

    // A stamp of the vault that IS open indexes as before.
    std::fs::write(b_root.join("Note.md"), "b\n").unwrap();
    let current = VaultStamp::capture(&session).unwrap();
    crate::commands::fs::reindex_written(&session, &current, "Note.md");
    assert!(session.cache.read().unwrap().files.contains_key("Note.md"));
}

#[test]
fn flush_queued_across_a_vault_switch_writes_nothing() {
    // The save commands run off the main thread: a flush queued behind a
    // slow job must not write after the window moved to another vault
    // (whose state is loaded into the same slots).
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let session = Arc::new(VaultSession::new("main", Default::default()));
    session.publish_identity(crate::VaultIdentity {
        root: root.clone(),
        token: "tok".into(),
        id: "v".into(),
        case_insensitive: false,
    });
    *session.mutator.lock().unwrap() = Some(crate::FsioWorker::spawn());
    let handle = session.mutator.lock().unwrap().as_ref().unwrap().handle();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let blocker = std::thread::spawn(move || {
        handle.submit(move || {
            let _ = entered_tx.send(());
            let _ = release_rx.recv();
            Ok(())
        })
    });
    entered_rx.recv().unwrap();
    let s2 = Arc::clone(&session);
    let flusher = std::thread::spawn(move || flush_workspace(&s2));
    while session.recently_written.lock().unwrap().is_empty() {
        std::thread::yield_now();
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    session.index.begin(); // another vault opens in this window
    release_tx.send(()).unwrap();
    blocker.join().unwrap().unwrap();
    flusher.join().unwrap().unwrap();
    assert!(
        !root.join(".jasper/workspace.json").exists(),
        "a stale flush wrote after the vault switched"
    );
}
