//! The git backend against real local bare repositories.

use std::process::Command;

use super::super::harness::{round_trip, Device};
use super::super::store::ObjectStore;
use super::*;

const INDEX: &str = "jasper-sync/devices/0123456789abcdef.json";
const DEVICE_DIR: &str = "jasper-sync/devices/0123456789abcdef/";

struct Lab {
    dir: tempfile::TempDir,
    remote: GitRemote,
}

/// A fresh empty origin. `None` where git is not installed, in which case
/// these tests say nothing and pass.
fn lab() -> Option<Lab> {
    let git = git_program();
    if !Command::new(git).arg("--version").output().is_ok() {
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join("origin.git");
    assert!(Command::new(git)
        .args(["init", "--quiet", "--bare"])
        .arg(&origin)
        .status()
        .unwrap()
        .success());
    Some(Lab {
        remote: GitRemote {
            url: origin.to_string_lossy().into_owned(),
            branch: "main".into(),
        },
        dir,
    })
}

fn store(lab: &Lab, name: &str) -> GitStore {
    GitStore::open(&lab.dir.path().join(name), &lab.remote, name).unwrap()
}

fn text(store: &GitStore, key: &str) -> Option<String> {
    store
        .get(key)
        .unwrap()
        .map(|f| String::from_utf8(f.bytes).unwrap())
}

fn names(store: &GitStore, prefix: &str) -> Vec<(String, u64)> {
    let mut listed: Vec<(String, u64)> = store
        .list(prefix)
        .unwrap()
        .into_iter()
        .map(|i| (i.key, i.size))
        .collect();
    listed.sort();
    listed
}

#[test]
fn writes_are_readable_at_once_and_reach_others_after_the_push() {
    let Some(lab) = lab() else { return };
    let (a, b) = (store(&lab, "a"), &store(&lab, "b"));
    b.refresh().unwrap();
    assert_eq!(
        b.get(INDEX).unwrap(),
        None,
        "a new repository holds no branch yet, which is not an error"
    );

    a.put(INDEX, b"first").unwrap();
    let read = a.get(INDEX).unwrap().unwrap();
    assert_eq!(read.bytes, b"first");
    // Another device does not see a write that was not pushed.
    b.refresh().unwrap();
    assert_eq!(b.get(INDEX).unwrap(), None);
    a.flush().unwrap();
    b.refresh().unwrap();
    assert_eq!(text(b, INDEX).as_deref(), Some("first"));
    // The revision token is the blob id: equal content, equal token.
    assert_eq!(
        a.get(INDEX).unwrap().unwrap().etag,
        b.get(INDEX).unwrap().unwrap().etag
    );

    a.put(INDEX, b"second").unwrap();
    a.flush().unwrap();
    b.refresh().unwrap();
    assert_eq!(text(b, INDEX).as_deref(), Some("second"));
    assert_ne!(b.get(INDEX).unwrap().unwrap().etag, read.etag);

    a.delete(INDEX).unwrap();
    a.flush().unwrap();
    b.refresh().unwrap();
    assert_eq!(b.get(INDEX).unwrap(), None);
    // Deleting what is not there is not a write.
    assert_eq!(a.lock().pending.len(), 0);
    b.delete(INDEX).unwrap();
    assert!(b.lock().pending.is_empty());
}

#[test]
fn listing_returns_direct_children_with_sizes() {
    let Some(lab) = lab() else { return };
    let (a, b) = (store(&lab, "a"), &store(&lab, "b"));
    let shard = format!("{DEVICE_DIR}t/3.json");
    let version = format!("{DEVICE_DIR}v/pk-0123456789abcdef/01ARZ3NDEKTSV4RRFFQ69G5FAV");
    for (key, bytes) in [
        (INDEX, &b"first"[..]),
        (shard.as_str(), &b"{}"[..]),
        (version.as_str(), &b"object"[..]),
        ("notes/a.md", &b"note"[..]),
    ] {
        a.put(key, bytes).unwrap();
    }
    a.flush().unwrap();
    b.refresh().unwrap();
    assert!(names(b, "").is_empty(), "only directories at the root");
    assert!(names(b, "jasper-sync/").is_empty());
    assert_eq!(names(b, "jasper-sync/devices/"), [(INDEX.to_owned(), 5)]);
    assert!(
        names(b, DEVICE_DIR).is_empty(),
        "tables and versions are directories here"
    );
    assert_eq!(names(b, &format!("{DEVICE_DIR}t/")), [(shard, 2)]);
    assert_eq!(names(b, "notes/"), [("notes/a.md".to_owned(), 4)]);
    assert!(names(b, "nope/").is_empty());

    // Unpushed writes are part of what the writer lists.
    a.put("notes/b.md", b"longer note").unwrap();
    a.delete("notes/a.md").unwrap();
    assert_eq!(names(&a, "notes/"), [("notes/b.md".to_owned(), 11)]);
    assert_eq!(names(b, "notes/"), [("notes/a.md".to_owned(), 4)]);
}

#[test]
fn a_push_another_device_beat_is_replayed_on_its_tree() {
    let Some(lab) = lab() else { return };
    let (a, b) = (store(&lab, "a"), &store(&lab, "b"));
    a.refresh().unwrap();
    b.refresh().unwrap();
    a.put("notes/a.md", b"from a").unwrap();
    b.put("notes/b.md", b"from b").unwrap();
    b.flush().unwrap();
    // `a` still believes the branch is empty; its push is refused and retried.
    a.flush().unwrap();
    let c = store(&lab, "c");
    c.refresh().unwrap();
    assert_eq!(text(&c, "notes/a.md").as_deref(), Some("from a"));
    assert_eq!(text(&c, "notes/b.md").as_deref(), Some("from b"));
}

#[test]
fn unpushed_writes_survive_a_restart() {
    let Some(lab) = lab() else { return };
    let (origin, away) = (Path::new(&lab.remote.url), lab.dir.path().join("away.git"));
    // The remote cannot be reached while this device writes, and the process
    // ends with the commit made but not pushed.
    let a = store(&lab, "a");
    a.refresh().unwrap();
    a.put("notes/a.md", b"first").unwrap();
    std::fs::rename(origin, &away).unwrap();
    assert!(matches!(a.flush(), Err(StoreError::NotFound)));
    drop(a);

    // The next start pushes it.
    std::fs::rename(&away, origin).unwrap();
    store(&lab, "a").refresh().unwrap();
    let b = store(&lab, "b");
    b.refresh().unwrap();
    assert_eq!(text(&b, "notes/a.md").as_deref(), Some("first"));

    // And if the remote moved on in between, the leftover is replayed on top.
    let a = store(&lab, "a");
    a.refresh().unwrap();
    a.put("notes/a.md", b"second").unwrap();
    std::fs::rename(origin, &away).unwrap();
    assert!(a.flush().is_err());
    drop(a);
    std::fs::rename(&away, origin).unwrap();
    b.put("notes/b.md", b"from b").unwrap();
    b.flush().unwrap();
    store(&lab, "a").refresh().unwrap();
    let c = store(&lab, "c");
    c.refresh().unwrap();
    assert_eq!(text(&c, "notes/a.md").as_deref(), Some("second"));
    assert_eq!(text(&c, "notes/b.md").as_deref(), Some("from b"));
}

#[test]
fn keys_are_validated_and_odd_paths_round_trip() {
    let Some(lab) = lab() else { return };
    let a = store(&lab, "a");
    for bad in ["", ".hidden", "a/../b", "/abs", "a/", "sp ace/..", "a\\b"] {
        assert!(
            matches!(a.put(bad, b"x"), Err(StoreError::InvalidKey(_))),
            "{bad:?}"
        );
        assert!(a.get(bad).is_err(), "{bad:?}");
    }
    assert!(matches!(a.list("a//"), Err(StoreError::InvalidKey(_))));
    assert!(matches!(a.list("a"), Err(StoreError::InvalidKey(_))));

    let odd = "notes/caf\u{e9}/a\tb and c.md";
    a.put(odd, "as-is".as_bytes()).unwrap();
    assert_eq!(text(&a, odd).as_deref(), Some("as-is"));
    assert_eq!(names(&a, "notes/caf\u{e9}/"), [(odd.to_owned(), 5)]);
    a.flush().unwrap();
    let b = store(&lab, "b");
    b.refresh().unwrap();
    assert_eq!(text(&b, odd).as_deref(), Some("as-is"));

    // A file name that reads like a pattern is still one name.
    let pattern = "notes/[draft]*?.md";
    a.put(pattern, b"x").unwrap();
    assert_eq!(names(&a, "notes/"), [(pattern.to_owned(), 1)]);
    assert_eq!(text(&a, pattern).as_deref(), Some("x"));
    a.flush().unwrap();
    b.refresh().unwrap();
    assert_eq!(text(&b, pattern).as_deref(), Some("x"));

    // A directory where a file is expected is not an object.
    a.put("notes/inside.md", b"x").unwrap();
    a.flush().unwrap();
    assert!(matches!(a.get("notes"), Err(StoreError::InvalidKey(_))));
    assert_eq!(a.get("notes/nowhere.md").unwrap(), None);
}

#[test]
fn nothing_in_the_remote_can_run_here() {
    let Some(lab) = lab() else { return };
    // A hook planted in the clone never runs.
    let a = store(&lab, "a");
    let marker = lab.dir.path().join("hook-ran");
    let hooks = lab.dir.path().join("a/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
    std::fs::write(hooks.join("pre-push"), script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            hooks.join("pre-push"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    a.put("notes/a.md", b"x").unwrap();
    a.flush().unwrap();
    assert!(!marker.exists(), "a pre-push hook in the clone ran");

    // Only git, https and ssh transports are ever spoken.
    for url in [
        "git://127.0.0.1:1/x.git",
        "ext::sh -c id",
        "http://example.com/x.git",
        "fd::/dev/null",
    ] {
        assert!(
            GitStore::open(
                &lab.dir.path().join("x"),
                &GitRemote {
                    url: url.into(),
                    branch: "main".into()
                },
                "x"
            )
            .is_err(),
            "{url}"
        );
    }
    // A branch name git would read as an option or a revision.
    for branch in ["", "-x", "a..b", "@{1", "a b"] {
        assert!(
            GitStore::open(
                &lab.dir.path().join("y"),
                &GitRemote {
                    url: lab.remote.url.clone(),
                    branch: branch.into()
                },
                "y"
            )
            .is_err(),
            "{branch:?}"
        );
    }
}

#[test]
fn a_missing_remote_and_a_bad_credential_are_told_apart() {
    let Some(lab) = lab() else { return };
    let missing = GitRemote {
        url: lab
            .dir
            .path()
            .join("nope.git")
            .to_string_lossy()
            .into_owned(),
        branch: "main".into(),
    };
    let unmade = GitStore::open(&lab.dir.path().join("u"), &missing, "u").unwrap();
    assert!(matches!(unmade.refresh(), Err(StoreError::NotFound)));
    // From what git prints.
    for message in [
        "fatal: Authentication failed for 'https://github.com/u/r.git/'",
        "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
        "remote: HTTP Basic: Access denied\nfatal: Authentication failed",
        "git@github.com: Permission denied (publickey).",
    ] {
        assert_eq!(classify(message), StoreError::Unauthorized, "{message}");
    }
    for message in [
        "fatal: '/tmp/x.git' does not appear to be a git repository",
        "ERROR: Repository not found.",
        "fatal: repository 'https://github.com/u/r.git/' not found",
    ] {
        assert_eq!(classify(message), StoreError::NotFound, "{message}");
    }
    assert!(matches!(
        classify("error: some other failure"),
        StoreError::Io(_)
    ));
    assert!(matches!(classify(""), StoreError::Io(_)));
}

#[test]
fn head_reads_return_only_what_was_asked() {
    let Some(lab) = lab() else { return };
    let a = store(&lab, "a");
    let bytes: Vec<u8> = (0..100_000u32).map(|n| n as u8).collect();
    a.put("notes/big.bin", &bytes).unwrap();
    assert_eq!(
        a.get_head("notes/big.bin", 16).unwrap().unwrap(),
        bytes[..16]
    );
    assert_eq!(
        a.get_head("notes/big.bin", 0).unwrap().unwrap(),
        Vec::<u8>::new()
    );
    assert_eq!(a.get_head("notes/missing.bin", 16).unwrap(), None);
    // The rest of the object is still whole when read in full.
    assert_eq!(a.get("notes/big.bin").unwrap().unwrap().bytes, bytes);
}

#[test]
fn the_sync_engine_runs_over_a_git_remote() {
    let Some(lab) = lab() else { return };
    let (a_store, b_store) = (store(&lab, "device-a"), store(&lab, "device-b"));
    let (mut a, mut b) = (Device::new("Laptop"), Device::new("Phone"));
    // The readable copy is on for the laptop.
    a.settings.remote = super::super::state::RemoteConfig::Git {
        url: lab.remote.url.clone(),
        branch: "main".into(),
        mirror: true,
    };
    round_trip(&mut a, &a_store, &mut b, &b_store);

    // What the host shows is a plain commit with the notes at their real
    // paths, minus the one that was deleted. The branch is named: the
    // repository's own `HEAD` still points where `git init` left it.
    let listed = Command::new(git_program())
        .args([
            "-C",
            lab.remote.url.as_str(),
            "ls-tree",
            "-r",
            "--name-only",
            "refs/heads/main",
        ])
        .output()
        .unwrap();
    let tree = String::from_utf8(listed.stdout).unwrap();
    assert!(tree.contains("jasper-sync/devices/"), "{tree}");
    assert!(tree.contains("notes/from-the-phone.md"), "{tree}");
    assert!(!tree.contains("notes/a.md"), "{tree}");
    let log = Command::new(git_program())
        .args([
            "-C",
            lab.remote.url.as_str(),
            "log",
            "--format=%an <%ae>",
            "refs/heads/main",
        ])
        .output()
        .unwrap();
    assert!(String::from_utf8(log.stdout)
        .unwrap()
        .lines()
        .all(|line| line == "Jasper Sync <jasper@localhost>"));
}

#[test]
fn a_large_first_push_that_was_interrupted_goes_out_on_the_next_start() {
    let Some(lab) = lab() else { return };
    // About 1.5 MB of names: more than one command may normally print.
    let folder = format!("notes/{}", "long folder name ".repeat(8).trim_end());
    let count = 10_000;
    let (origin, away) = (
        lab.dir.path().join("origin.git"),
        lab.dir.path().join("away"),
    );
    {
        let a = store(&lab, "a");
        a.put(&format!("{folder}/0.md"), b"text").unwrap();
        let sha = a.lock().pending.values().next().cloned().unwrap();
        a.lock()
            .pending
            .extend((0..count).map(|i| (format!("{folder}/{i}.md"), sha.clone())));
        // The connection drops: the commit is recorded, the push is not made.
        std::fs::rename(&origin, &away).unwrap();
        a.flush().unwrap_err();
        std::fs::rename(&away, &origin).unwrap();
    }
    let a = store(&lab, "a");
    a.refresh().unwrap();
    assert!(a.lock().pending.is_empty(), "pushed");
    let b = store(&lab, "b");
    b.refresh().unwrap();
    assert_eq!(b.list(&format!("{folder}/")).unwrap().len(), count);
}

#[test]
fn an_interrupted_push_over_a_link_on_the_remote_is_recovered() {
    let Some(lab) = lab() else { return };
    // Someone committed a link at a note's path by hand.
    let a = store(&lab, "a");
    let target = a.write_link_commit("notes/a.md");
    assert!(a.get("notes/a.md").unwrap().is_some(), "{target}");
    a.put("notes/a.md", b"a real note").unwrap();
    a.put("notes/b.md", b"another").unwrap();
    let origin = lab.dir.path().join("origin.git");
    let away = lab.dir.path().join("away");
    std::fs::rename(&origin, &away).unwrap();
    a.flush().unwrap_err();
    std::fs::rename(&away, &origin).unwrap();
    drop(a);
    store(&lab, "a").refresh().unwrap();
    let b = store(&lab, "b");
    b.refresh().unwrap();
    assert_eq!(text(&b, "notes/a.md").as_deref(), Some("a real note"));
    assert_eq!(text(&b, "notes/b.md").as_deref(), Some("another"));
}

impl GitStore {
    /// Push a commit whose only entry is a symbolic link at `path`.
    fn write_link_commit(&self, path: &str) -> String {
        let run = |args: &[&str], stdin: &[u8], env: &[(&str, &str)]| {
            decode(self.git_env(args, stdin, env).unwrap())
                .trim()
                .to_owned()
        };
        let index = self.dir.join("link-index").to_string_lossy().into_owned();
        let env = [("GIT_INDEX_FILE", index.as_str())];
        let blob = run(&["hash-object", "-w", "--stdin"], b"b.md", &[]);
        let feed = format!("120000 {blob}\t{path}\0");
        run(
            &["update-index", "-z", "--index-info"],
            feed.as_bytes(),
            &env,
        );
        let tree = run(&["write-tree"], b"", &env);
        let who = ["-c", "user.name=T", "-c", "user.email=t@localhost"];
        let commit = run(
            &[&who[..], &["commit-tree", &tree, "-m", "link"]].concat(),
            b"",
            &[],
        );
        let to = format!("{commit}:refs/heads/{}", self.branch);
        run(&["push", "--quiet", "origin", &to], b"", &[]);
        self.refresh().unwrap();
        commit
    }
}
