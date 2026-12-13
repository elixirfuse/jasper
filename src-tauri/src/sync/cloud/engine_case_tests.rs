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
