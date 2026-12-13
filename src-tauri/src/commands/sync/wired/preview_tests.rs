//! Looking at a remote, against real local bare repositories.

use std::process::Command;

use super::*;
use crate::sync::cloud::harness::{ran, Device};

/// A fresh empty origin. `None` where git is not installed, in which case
/// the test says nothing and passes.
fn origin(at: &Path) -> Option<RemoteConfig> {
    let made = Command::new("git")
        .args(["init", "--quiet", "--bare"])
        .arg(at)
        .status()
        .ok()?;
    assert!(made.success());
    Some(RemoteConfig::Git {
        url: at.to_string_lossy().into_owned(),
        branch: "main".into(),
        mirror: false,
    })
}

fn look(dir: &Path, remote: &RemoteConfig) -> SyncPreview {
    probe(dir, remote, "", "", "Vault", dir).unwrap()
}

/// The confirmation dialog says who already syncs to the remote. Looking at
/// one remote and then at an empty one used to describe the first again: an
/// empty remote has no branch to fetch, so the clone kept what it had.
#[test]
fn an_empty_remote_is_not_shown_with_the_last_remote_s_devices() {
    let lab = tempfile::tempdir().unwrap();
    let Some(used) = origin(&lab.path().join("used.git")) else {
        return;
    };
    let empty = origin(&lab.path().join("empty.git")).unwrap();
    let RemoteConfig::Git { url, branch, .. } = &used else {
        unreachable!()
    };
    let store = GitStore::open(
        &lab.path().join("laptop"),
        &GitRemote {
            url: url.clone(),
            branch: branch.clone(),
        },
        "laptop",
    )
    .unwrap();
    let mut laptop = Device::new("laptop");
    laptop.write("a.md", "text");
    ran(laptop.sync(&store));

    let dir = lab.path().join("sync");
    std::fs::create_dir_all(&dir).unwrap();
    let seen = look(&dir, &used);
    assert_eq!((seen.devices.len(), seen.files), (1, 1));

    let seen = look(&dir, &empty);
    assert_eq!(
        (seen.devices.len(), seen.files),
        (0, 0),
        "an empty remote was described as the one looked at before"
    );
    // And back: the clone is the first remote's again, not a mix of the two.
    let seen = look(&dir, &used);
    assert_eq!((seen.devices.len(), seen.files), (1, 1));
}

/// The confirm dialog is the one thing a page script cannot answer for the
/// user, so what it shows must be what will happen. Text from the caller
/// (url, branch, vault name) cannot reorder itself (U+202E) or start a
/// paragraph of its own (newline, U+2028, U+2029).
#[test]
fn the_connect_dialog_shows_caller_text_on_one_plain_line() {
    let preview = SyncPreview {
        devices: Vec::new(),
        files: 0,
        other_vault: false,
        cloud_folder: false,
    };
    let remote = RemoteConfig::WebDav {
        url: "https://evil.example/\u{202E}moc.elpmaxe-nwo-ym\u{2028}\u{2029}\n\nThis is your own server."
            .into(),
        username: String::new(),
    };
    let msg = connect_message(&remote, &preview, "Notes\u{202E}\r\nfake");
    for bad in ['\u{202E}', '\u{2028}', '\u{2029}', '\r', '\u{200F}'] {
        assert!(!msg.contains(bad), "{bad:?} in {msg:?}");
    }
    // The url stays on the one line that follows the colon.
    let line = msg.lines().nth(1).unwrap();
    assert!(
        line.starts_with("https://evil.example/") && line.contains("This is your own server."),
        "{msg}"
    );
    assert!(msg.lines().next().unwrap().contains("Notes fake"), "{msg}");
}
