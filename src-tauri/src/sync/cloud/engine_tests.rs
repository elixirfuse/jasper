//! The sync rules themselves, one device per case, all sharing a remote.

use super::*;
use crate::sync::cloud::harness::*;
use crate::sync::cloud::keys::device_index;
use crate::sync::cloud::merge::ConflictPolicy;
use crate::sync::cloud::state::RemoteConfig;
use crate::sync::cloud::tables::decode_index;

const NOTE: &str = "notes/a.md";
const SEED: &str = "one\ntwo\nthree\n";

fn pair() -> (MemStore, Device, Device) {
    (MemStore::new(), Device::new("Laptop"), Device::new("Phone"))
}

fn texts(store: &MemStore, device_id: &str, path: &str) -> Vec<String> {
    versions(store, device_id, path)
        .iter()
        .map(|(_, _, content)| String::from_utf8(content.clone()).unwrap())
        .collect()
}

#[test]
fn an_edit_on_one_device_reaches_the_other() {
    let (store, mut a, mut b) = pair();
    a.write(NOTE, "first line\n");
    let written_at = a.now;
    let report = ran(a.sync(&store));
    assert_eq!(
        (report.uploaded, report.failed, report.touched.len()),
        (1, 0, 0),
        "nothing changed on disk here"
    );
    assert!(!b.exists(NOTE));
    let report = ran(b.sync(&store));
    assert_eq!((report.downloaded, report.failed), (1, 0));
    assert_eq!(b.text(NOTE), "first line\n");
    assert_eq!(
        b.mtime(NOTE),
        written_at,
        "the file keeps its own modification time"
    );
    idle(a.sync(&store));
    idle(b.sync(&store));

    let index = store
        .get(&device_index(&a.settings.device_id))
        .unwrap()
        .unwrap();
    assert_eq!(decode_index(&index.bytes).unwrap().device, "Laptop");
    assert_eq!(snapshot(&store).entries[NOTE].dev, a.settings.device_id);
}

#[test]
fn edits_to_different_lines_merge_and_reach_both_devices() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, SEED);
    a.write(NOTE, "ONE\ntwo\nthree\n");
    b.write(NOTE, "one\ntwo\nTHREE\n");
    a.sync(&store);
    assert_eq!(ran(b.sync(&store)).merged, 1);
    let merged = "ONE\ntwo\nTHREE\n";
    assert_eq!(b.text(NOTE), merged);
    assert_eq!(ran(a.sync(&store)).downloaded, 1);
    assert_eq!(a.text(NOTE), merged);
    idle(b.sync(&store));
    idle(a.sync(&store));
}

#[test]
fn two_edits_made_at_the_same_moment_still_merge() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, SEED);
    a.write(NOTE, "ONE\ntwo\nthree\n");
    b.write(NOTE, "one\ntwo\nTHREE\n");
    // Each device uploads to a remote that has not seen the other yet.
    let side = Forked::new(&store);
    b.sync(&side.side);
    a.sync(&store);
    side.merge(&store);
    // Whichever device looks first finds a version that does not name its
    // own: the sign that the other device never saw it. A plain download
    // would drop one of the two edits.
    b.sync(&store);
    a.sync(&store);
    let merged = "ONE\ntwo\nTHREE\n";
    assert_eq!(a.text(NOTE), merged);
    assert_eq!(b.text(NOTE), merged);
    idle(a.sync(&store));
    idle(b.sync(&store));
}

#[test]
fn overlapping_edits_take_the_remote_side_and_keep_the_local_text() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, SEED);
    a.write(NOTE, "A\ntwo\nthree\n");
    b.write(NOTE, "B\ntwo\nthree\n");
    b.sync(&store);
    let report = ran(a.sync(&store));
    assert_eq!(report.merged, 1);
    assert_eq!(
        a.text(NOTE),
        "B\ntwo\nthree\n",
        "no markers; the remote side wins the contested line"
    );
    assert!(
        a.codes().contains(&"merged-conflicts".to_owned()),
        "{:?}",
        a.codes()
    );
    // The text that lost the contested line is in File Recovery, and on the
    // remote as a version of its own, but not as the current one.
    assert_eq!(
        a.io.preserved(),
        vec![(NOTE.to_owned(), b"A\ntwo\nthree\n".to_vec())]
    );
    assert!(texts(&store, &a.settings.device_id, NOTE).contains(&"A\ntwo\nthree\n".to_owned()));
    let current = versions(&store, &a.settings.device_id, NOTE).pop().unwrap();
    assert_eq!(current.2, b"B\ntwo\nthree\n");
    assert_eq!(snapshot(&store).entries[NOTE].dev, a.settings.device_id);
    // The other device ends up with the same file.
    ran(b.sync(&store));
    assert_eq!(b.text(NOTE), "B\ntwo\nthree\n");
    idle(b.sync(&store));
}

#[test]
fn a_deletion_reaches_the_other_device() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "to be deleted\n");
    b.write("notes/keep.md", "stays\n");
    b.sync(&store);
    a.sync(&store);
    a.remove(NOTE);
    assert_eq!(ran(a.sync(&store)).deleted, 1);
    assert_eq!(ran(b.sync(&store)).deleted, 1);
    assert!(!b.exists(NOTE) && b.exists("notes/keep.md"));
    assert!(snapshot(&store).entries[NOTE].deleted);
    idle(a.sync(&store));
    idle(b.sync(&store));
}

#[test]
fn a_file_deleted_here_and_edited_there_comes_back() {
    // Deleted first. (A second note keeps the vault from looking emptied.)
    {
        let (store, mut a, mut b) = pair();
        a.seed(&mut b, &store, "notes/keep.md", "keep\n");
        a.seed(&mut b, &store, NOTE, "original\n");
        a.remove(NOTE);
        b.write(NOTE, "edited on the phone\n");
        a.sync(&store);
        assert_eq!(
            ran(b.sync(&store)).uploaded,
            1,
            "the edit is not undone by the deletion"
        );
        assert_eq!(ran(a.sync(&store)).downloaded, 1);
        assert_eq!(a.text(NOTE), "edited on the phone\n");
        idle(b.sync(&store));
    }
    {
        let (store, mut a, mut b) = pair();
        a.seed(&mut b, &store, "notes/keep.md", "keep\n");
        a.seed(&mut b, &store, NOTE, "original\n");
        a.remove(NOTE);
        b.write(NOTE, "edited on the phone\n");
        b.sync(&store);
        a.sync(&store);
        assert_eq!(a.text(NOTE), "edited on the phone\n");
        assert!(
            !snapshot(&store).entries[NOTE].deleted,
            "no deletion was ever published"
        );
    }
}

#[test]
fn an_edit_survives_a_deletion_made_at_the_same_moment() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, "notes/keep.md", "keep\n");
    a.seed(&mut b, &store, NOTE, "original\n");
    a.write(NOTE, "edited on the laptop\n");
    b.remove(NOTE);
    let side = Forked::new(&store);
    a.sync(&store);
    b.sync(&side.side);
    side.merge(&store);
    // The deletion is newer than the edit, but was made without seeing it.
    ran(a.sync(&store));
    assert!(a.exists(NOTE), "the edit is not deleted");
    assert!(
        a.codes().contains(&"kept-local".to_owned()),
        "{:?}",
        a.codes()
    );
    ran(b.sync(&store));
    assert_eq!(a.text(NOTE), "edited on the laptop\n");
    assert_eq!(b.text(NOTE), "edited on the laptop\n");
    assert!(!snapshot(&store).entries[NOTE].deleted);
    idle(a.sync(&store));
    idle(b.sync(&store));
}

#[test]
fn a_new_device_downloads_the_vault_and_adds_nothing() {
    let (store, mut a, mut b) = pair();
    a.write("notes/one.md", "1");
    a.write("notes/deep/two.md", "2");
    b.write("notes/three.md", "3");
    a.sync(&store);
    b.sync(&store);
    a.sync(&store);
    let mut c = Device::new("Tablet");
    let report = ran(c.sync(&store));
    assert_eq!((report.downloaded, report.uploaded), (3, 0));
    for (path, text) in [
        ("notes/one.md", "1"),
        ("notes/deep/two.md", "2"),
        ("notes/three.md", "3"),
    ] {
        assert_eq!(c.text(path), text);
    }
    idle(a.sync(&store));
    idle(b.sync(&store));
    idle(c.sync(&store));
    assert_eq!(snapshot(&store).devices.len(), 3);
}

#[test]
fn two_existing_vaults_merge_by_modification_time_on_first_sync() {
    let (store, mut a, mut b) = pair();
    a.write(NOTE, "from the laptop\n");
    b.advance(5 * 60_000);
    b.write(NOTE, "from the phone\n");
    b.write("notes/only-phone.md", "phone\n");
    a.sync(&store);
    let report = ran(b.sync(&store));
    assert_eq!((report.uploaded, report.downloaded), (2, 0));
    assert_eq!(ran(a.sync(&store)).downloaded, 2);
    assert_eq!(
        a.text(NOTE),
        "from the phone\n",
        "the newer file wins when there is nothing to merge against"
    );
    assert_eq!(b.text(NOTE), "from the phone\n");
    assert_eq!(a.text("notes/only-phone.md"), "phone\n");
    idle(b.sync(&store));
    // The laptop's text was not lost: it is the first version in the history.
    assert_eq!(
        texts(&store, &a.settings.device_id, NOTE)[0],
        "from the laptop\n"
    );
}

#[test]
fn the_older_file_loses_its_place_but_not_its_text() {
    let (store, mut a, mut b) = pair();
    b.write(NOTE, "older\n");
    a.advance(10 * 60_000);
    a.write(NOTE, "newer\n");
    a.sync(&store);
    ran(b.sync(&store));
    assert_eq!(b.text(NOTE), "newer\n");
    assert_eq!(
        b.io.preserved(),
        vec![(NOTE.to_owned(), b"older\n".to_vec())]
    );
    assert!(texts(&store, &b.settings.device_id, NOTE).contains(&"older\n".to_owned()));
    idle(a.sync(&store));
}

#[test]
fn a_rename_carries_the_history_to_the_new_name() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, "notes/old name.md", "same text\n");
    a.remove("notes/old name.md");
    a.write("notes/new name.md", "same text\n");
    let report = ran(a.sync(&store));
    assert_eq!((report.uploaded, report.deleted), (1, 1));
    let history = versions(&store, &a.settings.device_id, "notes/new name.md");
    assert_eq!(history[0].1.prev_path.as_deref(), Some("notes/old name.md"));
    let report = ran(b.sync(&store));
    assert_eq!((report.downloaded, report.deleted), (1, 1));
    assert_eq!(b.text("notes/new name.md"), "same text\n");
    assert!(!b.exists("notes/old name.md"));
    idle(a.sync(&store));
    idle(b.sync(&store));
}

#[test]
fn the_same_change_on_both_devices_needs_no_merge() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, SEED);
    a.write(NOTE, "same new text\n");
    b.write(NOTE, "same new text\n");
    a.sync(&store);
    assert_eq!(ran(b.sync(&store)).changes(), 0);
    assert_eq!(ran(a.sync(&store)).changes(), 0);
    idle(b.sync(&store));
    assert!(
        versions(&store, &b.settings.device_id, NOTE).is_empty(),
        "the phone never uploaded"
    );
    assert_eq!(
        versions(&store, &a.settings.device_id, NOTE).len(),
        2,
        "the seeded version and one edit"
    );
}

#[test]
fn binary_files_changed_on_both_devices_follow_the_newer_one() {
    // The newer file keeps its place on both devices.
    {
        let (store, mut a, mut b) = pair();
        a.seed(&mut b, &store, "i/image.png", "original");
        a.write("i/image.png", "from the laptop");
        b.advance(60_000);
        b.write("i/image.png", "from the phone");
        a.sync(&store);
        b.sync(&store);
        a.sync(&store);
        assert_eq!(a.text("i/image.png"), "from the phone");
        assert_eq!(b.text("i/image.png"), "from the phone");
    }
    // The older one leaves the disk, but its bytes stay in the history.
    {
        let (store, mut a, mut b) = pair();
        a.seed(&mut b, &store, "i/image.png", "original");
        b.write("i/image.png", "from the phone");
        a.advance(60_000);
        a.write("i/image.png", "from the laptop");
        a.sync(&store);
        ran(b.sync(&store));
        assert_eq!(b.text("i/image.png"), "from the laptop");
        assert!(
            b.io.preserved().is_empty(),
            "File Recovery holds Markdown only"
        );
        assert!(texts(&store, &b.settings.device_id, "i/image.png")
            .contains(&"from the phone".to_owned()));
        idle(a.sync(&store));
    }
}

#[test]
fn a_conflicted_copy_keeps_both_texts_when_asked() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, SEED);
    a.settings.conflict = ConflictPolicy::ConflictFile;
    a.write(NOTE, "A\ntwo\nthree\n");
    b.write(NOTE, "B\ntwo\nthree\n");
    b.sync(&store);
    let report = ran(a.sync(&store));
    assert_eq!(report.downloaded, 1);
    assert_eq!(a.text(NOTE), "B\ntwo\nthree\n");
    let name = find(&a.io.root.join("notes"), "a (Conflicted copy Laptop ");
    assert!(name.ends_with(".md"), "{name}");
    let copy = format!("notes/{name}");
    assert_eq!(a.text(&copy), "A\ntwo\nthree\n");
    assert!(
        a.io.preserved().is_empty(),
        "the copy is where the local text went"
    );
    // The copy is a real file, and syncs like one.
    ran(b.sync(&store));
    assert_eq!(b.text(&copy), "A\ntwo\nthree\n");
    idle(a.sync(&store));
    idle(b.sync(&store));
}

#[test]
fn filtered_paths_are_frozen_until_the_filter_lets_them_through() {
    let (store, mut a, mut b) = pair();
    a.settings.filter.types.image = false;
    b.write("notes/a.md", "text\n");
    b.write("images/photo.png", "image");
    b.write("data/table.csv", "csv");
    b.sync(&store);
    assert_eq!(
        ran(a.sync(&store)).downloaded,
        1,
        "images and unknown types are off for this device"
    );
    assert!(a.exists("notes/a.md") && !a.exists("images/photo.png") && !a.exists("data/table.csv"));
    // A device never deletes what it does not track.
    idle(a.sync(&store));
    idle(b.sync(&store));
    assert!(b.exists("images/photo.png") && b.exists("data/table.csv"));
    assert!(!snapshot(&store).entries["images/photo.png"].deleted);
    // Turning images on brings them in.
    a.settings.filter.types.image = true;
    assert_eq!(ran(a.sync(&store)).downloaded, 1);
    assert!(a.exists("images/photo.png"));
    // An excluded folder is left alone on both sides.
    a.settings.filter.excluded_folders.insert("notes".into());
    a.remove("notes/a.md");
    idle(a.sync(&store));
    assert!(
        b.exists("notes/a.md"),
        "the deletion of an excluded file is not synced"
    );
}

#[test]
fn hidden_and_app_paths_never_travel() {
    let (store, mut a, mut b) = pair();
    a.write("notes/ok.md", "fine\n");
    a.write(".jasper/app.json", "{}");
    a.write(".hidden.md", "secret\n");
    a.write("notes/.drafts/wip.md", "draft\n");
    a.write("jasper-sync/devices/notes.md", "collision\n");
    assert_eq!(ran(a.sync(&store)).uploaded, 1);
    assert!(!store
        .keys()
        .iter()
        .any(|key| key.contains(".jasper") || key.contains("hidden") || key.contains(".drafts")));
    assert!(!store
        .keys()
        .contains(&"jasper-sync/devices/notes.md".to_owned()));
    ran(b.sync(&store));
    assert_eq!(b.text("notes/ok.md"), "fine\n");
    assert!(
        !b.exists(".jasper/app.json")
            && !b.exists(".hidden.md")
            && !b.exists("notes/.drafts/wip.md")
    );
}

#[test]
fn the_readable_copy_follows_the_vault_on_a_git_remote() {
    let (store, mut a, mut b) = pair();
    a.settings.remote = RemoteConfig::Git {
        url: "/srv/git/notes.git".into(),
        branch: "main".into(),
        mirror: true,
    };
    a.write("notes/a.md", "mirrored\n");
    a.write("notes/b.md", "also\n");
    a.sync(&store);
    let mirrored = |path: &str| store.get(path).unwrap().map(|f| f.bytes);
    assert_eq!(mirrored("notes/a.md").unwrap(), b"mirrored\n");
    assert_eq!(mirrored("notes/b.md").unwrap(), b"also\n");
    a.remove("notes/a.md");
    a.sync(&store);
    assert_eq!(mirrored("notes/a.md"), None);
    assert_eq!(mirrored("notes/b.md").unwrap(), b"also\n");
    // No other remote keeps one, and on git it can be switched off.
    b.write("notes/c.md", "not mirrored\n");
    b.sync(&store);
    assert_eq!(mirrored("notes/c.md"), None);
    if let RemoteConfig::Git { mirror, .. } = &mut a.settings.remote {
        *mirror = false;
    }
    a.write("notes/d.md", "copy switched off\n");
    a.sync(&store);
    assert_eq!(mirrored("notes/d.md"), None);
}

#[test]
fn a_restart_between_cycles_changes_nothing() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, NOTE, "saved\n");
    // The device restarts: settings and state come back from disk, the
    // session cache is gone.
    let dir = tempfile::tempdir().unwrap();
    crate::sync::cloud::state::save_config(dir.path(), &b.settings).unwrap();
    crate::sync::cloud::state::save_state(dir.path(), &b.state).unwrap();
    b.settings = crate::sync::cloud::state::load_config(dir.path())
        .unwrap()
        .unwrap();
    b.state = crate::sync::cloud::state::load_state(dir.path()).unwrap();
    b.cache = RemoteCache::default();
    idle(b.sync(&store));
    a.write(NOTE, "changed\n");
    a.sync(&store);
    assert_eq!(ran(b.sync(&store)).downloaded, 1);
    assert_eq!(b.text(NOTE), "changed\n");
}

#[test]
fn a_rename_right_after_a_sync_keeps_its_history_too() {
    let (store, mut a, mut b) = pair();
    a.seed(&mut b, &store, "notes/keep.md", "keep\n");
    a.write("Untitled.md", "same text\n");
    a.advance(FLUX_WINDOW_MS);
    a.sync_now(&store, false);
    let at = |name: &str| a.io.root.join(name);
    std::fs::rename(at("Untitled.md"), at("Plan.md")).unwrap();
    // An unrelated new note does not wait.
    a.edit("notes/other.md", "other\n");
    a.advance(6_000);
    let report = ran(a.sync_now(&store, false));
    assert_eq!(
        (report.uploaded, report.deleted, report.retry_soon),
        (1, 0, true)
    );
    a.advance(6_000);
    let report = ran(a.sync_now(&store, false));
    assert_eq!((report.uploaded, report.deleted), (1, 1));
    let history = versions(&store, &a.settings.device_id, "Plan.md");
    assert_eq!(history[0].1.prev_path.as_deref(), Some("Untitled.md"));
}
