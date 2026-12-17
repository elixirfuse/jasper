//! Real-filesystem watcher test: drives the production debouncer
//! ([`watch_vault_root`]) against a temp vault and checks that each operation
//! still reaches the frontend as the same Jasper event kind. Pins the
//! notify / notify-debouncer-full upgrade (6 / 0.3 to 9 / 0.8). On macOS the
//! rename step fails with a file-ID cache (`RecommendedCache`, and 0.3's
//! `FileIdMap`): the pair collapses to "created" for the destination only.
//!
//! Timeouts are generous on purpose: macOS FSEvents can deliver late on a
//! loaded machine, and a step only waits as long as it needs to.

use super::*;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::mpsc;

type Seen = Vec<(&'static str, String)>;

const STEP_TIMEOUT: Duration = Duration::from_secs(20);
/// Quiet period after a step is satisfied, so a straggler from one step does
/// not land in the next one's observations.
const SETTLE: Duration = Duration::from_millis(1500);

fn push(seen: &mut Seen, res: DebounceEventResult, root: &Path) {
    for ev in res.expect("watcher reported an error") {
        let Some(kind) = jasper_kind(&ev.kind) else {
            continue;
        };
        for path in &ev.paths {
            if let Ok(rel) = path.strip_prefix(root) {
                seen.push((kind, rel.to_string_lossy().replace('\\', "/")));
            }
        }
    }
}

fn collect(
    rx: &mpsc::Receiver<DebounceEventResult>,
    root: &Path,
    done: impl Fn(&Seen) -> bool,
) -> Seen {
    let mut seen = Vec::new();
    let deadline = Instant::now() + STEP_TIMEOUT;
    while Instant::now() < deadline && !done(&seen) {
        if let Ok(res) = rx.recv_timeout(Duration::from_millis(100)) {
            push(&mut seen, res, root);
        }
    }
    let settle = Instant::now() + SETTLE;
    while Instant::now() < settle {
        if let Ok(res) = rx.recv_timeout(Duration::from_millis(100)) {
            push(&mut seen, res, root);
        }
    }
    seen
}

fn kinds(seen: &Seen, rel: &str) -> BTreeSet<&'static str> {
    seen.iter()
        .filter(|(_, p)| p == rel)
        .map(|(k, _)| *k)
        .collect()
}

#[test]
fn real_fs_create_modify_rename_delete_map_to_jasper_kinds() {
    let dir = tempfile::tempdir().unwrap();
    // Production roots are canonical; FSEvents reports /private/var paths.
    let root = dir.path().canonicalize().unwrap();
    let (tx, rx) = mpsc::channel();
    let _watcher = watch_vault_root(&root, tx).expect("watcher starts");
    // Let the backend arm before the first write.
    std::thread::sleep(Duration::from_millis(500));

    std::fs::write(root.join("a.md"), "one").unwrap();
    let created = collect(&rx, &root, |s| kinds(s, "a.md").contains("created"));
    eprintln!("create: {created:?}");
    assert!(
        kinds(&created, "a.md").contains("created"),
        "create: {created:?}"
    );
    assert!(!kinds(&created, "a.md").contains("removed"), "{created:?}");

    std::fs::write(root.join("a.md"), "two, and longer").unwrap();
    // FSEvents may coalesce the earlier create flag into this event, so a
    // content edit can surface as "created" (seen on notify 6 too). Both kinds
    // reindex the note the same way.
    let edited = |s: &Seen| {
        let k = kinds(s, "a.md");
        k.contains("modified") || k.contains("created")
    };
    let modified = collect(&rx, &root, edited);
    eprintln!("modify: {modified:?}");
    assert!(edited(&modified), "modify: {modified:?}");
    assert!(
        !kinds(&modified, "a.md").contains("removed"),
        "{modified:?}"
    );

    std::fs::rename(root.join("a.md"), root.join("b.md")).unwrap();
    let renamed = collect(&rx, &root, |s| {
        kinds(s, "a.md").contains("renamed") && kinds(s, "b.md").contains("renamed")
    });
    eprintln!("rename: {renamed:?}");
    assert!(
        kinds(&renamed, "a.md").contains("renamed"),
        "rename source: {renamed:?}"
    );
    assert!(
        kinds(&renamed, "b.md").contains("renamed"),
        "rename destination: {renamed:?}"
    );

    std::fs::remove_file(root.join("b.md")).unwrap();
    let removed = collect(&rx, &root, |s| kinds(s, "b.md").contains("removed"));
    eprintln!("delete: {removed:?}");
    assert!(
        kinds(&removed, "b.md").contains("removed"),
        "delete: {removed:?}"
    );

    // A file created and removed inside one debounce window (an editor's temp
    // file). Debouncer 0.8 reports the removal; notify 6 / 0.3 on macOS
    // surfaced it as "modified", so the tree and plugins believed it existed.
    std::fs::write(root.join("t.md"), "scratch").unwrap();
    std::fs::remove_file(root.join("t.md")).unwrap();
    let transient = collect(&rx, &root, |s| kinds(s, "t.md").contains("removed"));
    eprintln!("create+delete in one window: {transient:?}");
    assert!(
        kinds(&transient, "t.md").contains("removed"),
        "create+delete: {transient:?}"
    );
}
