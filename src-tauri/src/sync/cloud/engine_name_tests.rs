//! Control characters in names, end to end. Windows cannot make such a file,
//! and this app no longer gives one to a new file, so a remote's is not
//! downloaded either. Files already here under such a name go on syncing.
#![cfg(unix)]

use crate::sync::cloud::harness::*;

const BAD: &str = "\u{4} twice.md";

#[test]
fn a_remote_file_with_a_control_character_is_left_on_the_remote() {
    let store = MemStore::new();
    let mut a = Device::new("A");
    let mut b = Device::new("B");
    a.settings.filter.types.other = true;
    b.settings.filter.types.other = true;
    a.write(BAD, "text\n");
    a.write("sub\u{4}/a.md", "in a folder\n");
    // What Finder makes for a folder with an icon of its own.
    a.write("Icon\r", "");
    a.write("fine.md", "fine\n");
    ran(a.sync(&store));

    for _ in 0..3 {
        let report = ran(b.sync(&store));
        assert_eq!(report.failed, 0, "{:?}", b.state.log);
    }
    assert_eq!(b.text("fine.md"), "fine\n");
    for rel in [BAD, "sub\u{4}", "Icon\r"] {
        assert!(!b.exists(rel), "{rel:?} was made");
        assert!(a.exists(rel), "{rel:?} is gone from A");
    }
    // Said once per file, and not about Finder's file: nobody can rename that.
    let told: Vec<_> = b
        .state
        .log
        .iter()
        .filter(|e| e.code == "bad-name")
        .collect();
    assert_eq!(told.len(), 2, "{:?}", b.state.log);
    assert!(told.iter().all(|e| !e.error));

    // Not having it is not a deletion: A keeps its file, and a proper name
    // brings it over.
    ran(a.sync(&store));
    assert_eq!(a.text(BAD), "text\n");
    std::fs::rename(a.io.root.join(BAD), a.io.root.join("twice.md")).unwrap();
    ran(a.sync(&store));
    ran(b.sync(&store));
    assert_eq!(b.text("twice.md"), "text\n");
}

#[test]
fn a_file_that_is_on_both_devices_already_goes_on_syncing() {
    let store = MemStore::new();
    let mut a = Device::new("A");
    let mut b = Device::new("B");
    // As two devices that synced it with an earlier version have it.
    for dev in [&mut a, &mut b] {
        dev.write(BAD, "one\n");
        dev.write("sub\u{4}/a.md", "one\n");
        ran(dev.sync(&store));
    }
    a.write(BAD, "two\n");
    // A new note in a folder that is there: only its own name is new.
    a.write("sub\u{4}/new.md", "new\n");
    ran(a.sync(&store));
    ran(b.sync(&store));
    assert_eq!(b.text(BAD), "two\n");
    assert_eq!(b.text("sub\u{4}/new.md"), "new\n");

    a.remove(BAD);
    ran(a.sync(&store));
    ran(b.sync(&store));
    assert!(!b.exists(BAD));
    assert!(
        !b.codes().iter().any(|c| c == "bad-name"),
        "{:?}",
        b.codes()
    );
}
