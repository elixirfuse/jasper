//! Case twins end to end, on the real file system of the machine running the
//! tests. The bug only exists on a case-insensitive disk (macOS, Windows), so
//! on a case-sensitive one these tests return early.

use crate::sync::cloud::harness::*;

fn case_insensitive(dev: &Device) -> bool {
    let probe = dev.io.root.join("CaseProbe");
    std::fs::write(&probe, b"x").unwrap();
    let folded = dev.io.root.join("caseprobe").exists();
    std::fs::remove_file(probe).unwrap();
    folded
}

#[test]
fn case_twins_from_two_devices_are_never_overwritten_or_deleted() {
    let store = MemStore::new();
    let mut a = Device::new("Linux A");
    let mut c = Device::new("Linux C");
    let mut b = Device::new("Mac");
    if !case_insensitive(&b) {
        return;
    }
    a.write("Note.md", "from A\n");
    ran(a.sync(&store));
    c.write("note.md", "from C\n");
    ran(c.sync(&store));

    // Two cycles: the first used to overwrite one twin with the other, the
    // second then sent a deletion of the hidden twin to every device.
    ran(b.sync(&store));
    ran(b.sync(&store));
    let remote = snapshot(&store);
    for twin in ["Note.md", "note.md"] {
        assert!(
            remote.entries.get(twin).is_some_and(|e| !e.deleted),
            "{twin} was deleted on the remote"
        );
    }
    // Whichever twin the Mac kept, its text is that twin's own.
    let kept = std::fs::read_dir(&b.io.root)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|n| n.eq_ignore_ascii_case("note.md"))
        .expect("one twin is on the Mac");
    let want = if kept == "Note.md" {
        "from A\n"
    } else {
        "from C\n"
    };
    assert_eq!(b.text(&kept), want);
    // One log line, not one per cycle.
    let clashes = b.codes().iter().filter(|c| *c == "name-clash").count();
    assert_eq!(clashes, 1, "{:?}", b.codes());
}

/// A rename that is seen within the wait after a sync: the old name is held,
/// so the new one waits with it instead of going out alone.
#[test]
fn a_case_rename_right_after_a_sync_leaves_one_name_everywhere() {
    let store = MemStore::new();
    let (mut a, mut b) = (Device::new("Mac"), Device::new("Other Mac"));
    if !case_insensitive(&a) {
        return;
    }
    a.seed(&mut b, &store, "notes/keep.md", "keep\n");
    a.write("note.md", "text\n");
    a.advance(super::FLUX_WINDOW_MS);
    ran(a.sync_now(&store, false));
    ran(b.sync(&store));
    let rename = |from: &str, to: &str, a: &Device| {
        std::fs::rename(a.io.root.join(from), a.io.root.join(to)).unwrap();
    };
    for (from, to) in [("note.md", "Note.md"), ("Note.md", "note.md")] {
        rename(from, to, &a);
        a.advance(6_000);
        let report = ran(a.sync_now(&store, false));
        assert_eq!((report.changes(), report.retry_soon), (0, true), "{to}");
        a.advance(6_000);
        ran(a.sync_now(&store, false));
        let live: Vec<String> = snapshot(&store)
            .entries
            .into_iter()
            .filter(|(path, entry)| !entry.deleted && !path.contains('/'))
            .map(|(path, _)| path)
            .collect();
        assert_eq!(live, [to]);
    }
    ran(b.sync(&store));
    a.write("note.md", "edited later\n");
    ran(a.sync(&store));
    ran(b.sync(&store));
    assert_eq!(b.text("note.md"), "edited later\n");
    for device in [&a, &b] {
        assert!(!device.codes().contains(&"name-clash".to_owned()));
    }
}

/// macOS takes both ways of writing an accent for one name in every
/// alphabet, and [`case_key`](super::super::keys::case_key) knows only the
/// Latin one. The old name still answers after such a rename.
#[test]
fn a_rename_that_changes_only_the_accent_encoding_goes_through() {
    const APART: &str = "notes/\u{438}\u{306}.md";
    const COMPOSED: &str = "notes/\u{439}.md";
    let store = MemStore::new();
    let (mut a, mut b) = (Device::new("Mac"), Device::new("Other Mac"));
    a.seed(&mut b, &store, "notes/keep.md", "keep\n");
    a.seed(&mut b, &store, APART, "text\n");
    if !a.exists(COMPOSED) {
        return;
    }
    std::fs::rename(a.io.root.join(APART), a.io.root.join(COMPOSED)).unwrap();
    let report = ran(a.sync(&store));
    assert_eq!((report.uploaded, report.deleted), (1, 1));
    assert!(!report.retry_soon);
    ran(b.sync(&store));
    assert_eq!(b.text(COMPOSED), "text\n");
    idle(a.sync(&store));
    idle(b.sync(&store));
}
