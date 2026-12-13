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
