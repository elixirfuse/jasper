//! The git backend against real local bare repositories.

use std::process::Command;

use super::super::harness::{ran, round_trip, Device};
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

/// A version key as long as real ones get: 93 bytes.
fn version_key_of(path: &str) -> String {
    let id = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
    super::super::keys::version_key("0123456789abcdef", &super::super::keys::path_key(path), id)
}

#[test]
fn a_missing_object_with_a_long_key_is_missing_and_not_an_error() {
    let Some(lab) = lab() else { return };
    let a = store(&lab, "a");
    a.put(INDEX, b"first").unwrap();
    a.flush().unwrap();
    let long = format!("notes/{}.md", "long name ".repeat(20).trim_end());
    for key in [version_key_of("notes/a longer name than most.md"), long] {
        assert_eq!(a.get(&key).unwrap(), None, "{key}");
        assert_eq!(a.get_head(&key, 16).unwrap(), None, "{key}");
        a.delete(&key).unwrap();
        assert!(a.lock().pending.is_empty(), "{key}");
    }
}

/// A device was away while a second and a third one edited its note in turn:
/// the version between is looked for under every device.
#[test]
fn a_device_that_was_away_gets_an_edit_made_on_top_of_an_edit() {
    const LONG: &str = "notes/a name as long as names get in practice.md";
    let Some(lab) = lab() else { return };
    let stores = [store(&lab, "a"), store(&lab, "b"), store(&lab, "c")];
    let [a_store, b_store, c_store] = &stores;
    let (mut a, mut b, mut c) = (Device::new("A"), Device::new("B"), Device::new("C"));
    a.write(LONG, "one\n");
    ran(a.sync(a_store));
    ran(b.sync(b_store));
    ran(c.sync(c_store));
    c.advance(1_000);
    c.write(LONG, "one\ntwo\n");
    ran(c.sync(c_store));
    ran(b.sync(b_store));
    b.advance(60_000);
    b.write(LONG, "one\ntwo\nthree\n");
    ran(b.sync(b_store));
    let report = ran(a.sync(a_store));
    assert_eq!(
        (report.failed, report.downloaded),
        (0, 1),
        "{:?}",
        a.state.log
    );
    assert_eq!(a.text(LONG), "one\ntwo\nthree\n");
}

/// Its messages are read, so they have to be in the language they are
/// compared with. The variables are looked at on the command: setting them
/// for this process would race every other test.
#[test]
fn git_is_asked_to_speak_english_whatever_the_user_speaks() {
    let Some(lab) = lab() else { return };
    let command = store(&lab, "a").command();
    let value = |name: &str| {
        command
            .get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value)
            .map(|value| value.to_string_lossy().into_owned())
    };
    assert_eq!(value("LC_ALL").as_deref(), Some("C"));
    assert_eq!(value("LANG"), None);
}

#[cfg(unix)]
#[test]
fn a_push_the_server_refuses_says_what_the_server_said() {
    use std::os::unix::fs::PermissionsExt;
    let Some(lab) = lab() else { return };
    let hook = lab.dir.path().join("origin.git/hooks/pre-receive");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    // The number must not make it a credential problem.
    let script = "#!/bin/sh\necho 'secret 403 not found in the vault' >&2\nexit 1\n";
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let a = store(&lab, "a");
    a.put("notes/a.md", b"x").unwrap();
    let Err(StoreError::Io(message)) = a.flush() else {
        panic!("the push went through");
    };
    assert!(message.contains("pre-receive hook declined"), "{message}");
    assert!(
        message.contains("secret 403 not found in the vault"),
        "{message}"
    );
}

fn commits(lab: &Lab) -> String {
    let counted = Command::new(git_program())
        .args(["-C", &lab.remote.url, "rev-list", "--count", "main"])
        .output()
        .unwrap();
    String::from_utf8(counted.stdout).unwrap().trim().to_owned()
}

/// The readable copy a download writes is the one the other device pushed.
#[test]
fn a_download_does_not_push_a_commit_that_changes_nothing() {
    let Some(lab) = lab() else { return };
    let (a_store, b_store) = (store(&lab, "a"), store(&lab, "b"));
    let (mut a, mut b) = (Device::new("Laptop"), Device::new("Phone"));
    for device in [&mut a, &mut b] {
        device.settings.remote = super::super::state::RemoteConfig::Git {
            url: lab.remote.url.clone(),
            branch: "main".into(),
            mirror: true,
        };
    }
    a.write("notes/a.md", "one\n");
    ran(a.sync(&a_store));
    ran(b.sync(&b_store));
    a.write("notes/a.md", "one\ntwo\n");
    ran(a.sync(&a_store));
    let before = commits(&lab);
    assert_eq!(ran(b.sync(&b_store)).downloaded, 1);
    assert_eq!(commits(&lab), before);
    assert!(b_store.lock().pending.is_empty());
    assert_eq!(b_store.pending_commit().unwrap(), None);
    // Real changes still go out.
    b.write("notes/b.md", "b\n");
    ran(b.sync(&b_store));
    assert_eq!(ran(a.sync(&a_store)).downloaded, 1);
}

// ── a slow line ─────────────────────────────────────────────────────────

/// A store that reaches the origin through `script`, which stands in for
/// ssh: it is run as `script host "git-upload-pack '/path'"`.
#[cfg(unix)]
fn over_ssh(lab: &Lab, name: &str, script: &str) -> GitStore {
    use std::os::unix::fs::PermissionsExt;
    let program = lab.dir.path().join(format!("{name}-ssh"));
    // Git asks an ssh it does not know whether it is OpenSSH, with `-G`.
    let script = format!("#!/bin/sh\n[ \"$1\" = -G ] && exit 1\n{script}\n");
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let remote = GitRemote {
        url: format!("ssh://localhost{}", lab.remote.url),
        branch: "main".into(),
    };
    let store = GitStore::open(&lab.dir.path().join(name), &remote, name).unwrap();
    let program = program.to_string_lossy();
    store
        .git(&["config", "core.sshCommand", &program], b"", 0)
        .unwrap();
    store
}

/// Passes on 20 kB every fifth of a second.
#[cfg(unix)]
const SLOW: &str = r#"
part=$0.$$
slow() {
  while dd bs=20000 count=1 2>/dev/null >"$part" && [ -s "$part" ]; do
    cat "$part"
    sleep 0.2
  done
  rm -f "$part"
}
"#;

/// 40 files of 20 kB that do not compress: at least 8 seconds of [`SLOW`].
#[cfg(unix)]
fn put_much(store: &GitStore) {
    for i in 0..40 {
        let mut bytes = vec![0u8; 20_000];
        getrandom::fill(&mut bytes).unwrap();
        store.put(&format!("i/{i}.png"), &bytes).unwrap();
    }
}

#[cfg(unix)]
const STALL: Duration = Duration::from_secs(3);

#[cfg(unix)]
#[test]
fn a_slow_push_that_makes_progress_is_not_cut_off() {
    let Some(lab) = lab() else { return };
    let mut a = over_ssh(&lab, "a", &format!("{SLOW}slow | eval \"$2\""));
    a.patience.stall = STALL;
    put_much(&a);
    let started = Instant::now();
    a.flush().unwrap();
    assert!(started.elapsed() > STALL, "too fast to say anything");
    let b = store(&lab, "b");
    b.refresh().unwrap();
    assert_eq!(b.list("i/").unwrap().len(), 40);
}

#[cfg(unix)]
#[test]
fn a_slow_fetch_that_makes_progress_is_not_cut_off() {
    let Some(lab) = lab() else { return };
    let a = store(&lab, "a");
    put_much(&a);
    a.flush().unwrap();
    let mut b = over_ssh(&lab, "b", &format!("{SLOW}eval \"$2\" | slow"));
    b.patience.stall = STALL;
    // Git says nothing while it unpacks this few files, so the first attempt
    // is given up on. The next one is not, and there is no third.
    assert_eq!(b.refresh(), Err(StoreError::Io(TOO_SLOW.into())));
    let started = Instant::now();
    b.refresh().unwrap();
    assert!(started.elapsed() > STALL, "too fast to say anything");
    assert_eq!(b.list("i/").unwrap().len(), 40);
}

/// Progress or not, sync that was told to stop does not go on for an hour.
#[cfg(unix)]
#[test]
fn a_long_push_ends_when_sync_is_stopped_and_goes_out_later() {
    let Some(lab) = lab() else { return };
    let stop = Arc::new(AtomicBool::new(true));
    let mut a = over_ssh(&lab, "a", &format!("{SLOW}slow | eval \"$2\"")).until(stop);
    a.patience.stall = Duration::from_secs(1);
    put_much(&a);
    let started = Instant::now();
    assert_eq!(a.flush(), Err(StoreError::Io(CLOSED.into())));
    assert!(started.elapsed() < Duration::from_secs(6));
    drop(a);
    let a = store(&lab, "a");
    a.refresh().unwrap();
    assert!(a.lock().pending.is_empty());
    assert_eq!(a.list("i/").unwrap().len(), 40);
    // One that is done in time is let finish: the last edits get out.
    let a = store(&lab, "a").until(Arc::new(AtomicBool::new(true)));
    a.put("notes/last.md", b"x").unwrap();
    a.flush().unwrap();
}

#[cfg(unix)]
#[test]
fn a_transfer_that_hangs_is_ended_with_everything_it_started() {
    let Some(lab) = lab() else { return };
    let pid_file = lab.dir.path().join("pid");
    let script = format!("echo $$ >'{}'\nsleep 60", pid_file.display());
    let mut a = over_ssh(&lab, "a", &script);
    a.patience.stall = Duration::from_secs(2);
    let error = a.refresh().unwrap_err().to_string();
    assert_eq!(error, "git did not finish in time");
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    let alive = || {
        let asked = Command::new("kill").args(["-0", pid.trim()]).output();
        asked.unwrap().status.success()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while alive() {
        assert!(Instant::now() < deadline, "the helper was left running");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_progress_git_prints_is_not_read_as_an_error() {
    let printed = "Enumerating objects: 403, done.\n\
        Counting objects:  40% (403/1000)\rCounting objects: 100% (1000/1000), done.\n\
        Delta compression using up to 8 threads\n\
        Writing objects:  40% (403/1000), 1.2 MiB | 401.00 KiB/s\r\
        Total 1000 (delta 401), reused 0 (delta 0), pack-reused 0 (from 0)\n\
        remote: Enumerating objects: 40\rremote: Enumerating objects: 403, done.        \n\
        remote: Total 403 (delta 1), reused 0 (delta 0)        \n\
        fatal: the remote end hung up unexpectedly\n";
    let left = without_progress(printed);
    assert_eq!(left, "fatal: the remote end hung up unexpectedly");
    assert!(matches!(classify(&left), StoreError::Io(_)));
    // Errors that carry a number are still there.
    for error in [
        "fatal: unable to access 'https://x.org/r.git/': The requested URL returned error: 403",
        "error: RPC failed; HTTP 403 curl 22 The requested URL returned error: 403",
        "The requested URL returned error: 401",
        "remote: Permission to u/r.git denied to u.\nfatal: error 403",
    ] {
        assert_eq!(without_progress(error), error);
        assert_eq!(classify(error), StoreError::Unauthorized);
    }
}
