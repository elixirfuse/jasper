use super::*;
use std::fs;

#[test]
fn sensitive_paths_are_refused() {
    let app_cfg = Path::new("/tmp/jasper-test-cfg");
    assert!(is_sensitive_path(
        Path::new("/tmp/jasper-test-cfg/jasper.json"),
        Some(app_cfg)
    ));
    assert!(is_sensitive_path(
        Path::new("/tmp/jasper-test-cfg"),
        Some(app_cfg)
    ));
    assert!(is_sensitive_path(Path::new("/etc/passwd"), None));
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let canon = std::fs::canonicalize(&home).unwrap_or(home);
        assert!(is_sensitive_path(&canon.join(".ssh/id_rsa"), None));
        assert!(is_sensitive_path(&canon.join(".gnupg/secring.gpg"), None));
        assert!(is_sensitive_path(&canon.join(".aws/credentials"), None));
    }
}

#[test]
fn mint_caps_and_revocation() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("doc.txt");
    fs::write(&file, "hello").unwrap();

    let handles = PluginFsHandles::default();
    let desc = handles
        .mint("p1", &file, HandleKind::File, false, None)
        .unwrap();
    assert_eq!(desc.handle_id.len(), 32);
    assert_eq!(desc.name, "doc.txt");
    assert_eq!(desc.kind, HandleKind::File);
    assert!(!desc.writable);
    assert!(handles.get(&desc.handle_id).is_some());

    // Refuse minting app config dir.
    let cfg_dir = tempfile::tempdir().unwrap();
    let cfg_file = cfg_dir.path().join("jasper.json");
    fs::write(&cfg_file, "{}").unwrap();
    assert!(handles
        .mint(
            "p1",
            &cfg_file,
            HandleKind::File,
            false,
            Some(cfg_dir.path())
        )
        .is_err());

    // Revoke single handle.
    assert!(handles.revoke(&desc.handle_id));
    assert!(handles.get(&desc.handle_id).is_none());

    // Revoke by plugin id.
    let d1 = handles
        .mint("pa", &file, HandleKind::File, false, None)
        .unwrap();
    let d2 = handles
        .mint("pb", &file, HandleKind::File, false, None)
        .unwrap();
    handles.revoke_plugin("pa");
    assert!(handles.get(&d1.handle_id).is_none());
    assert!(handles.get(&d2.handle_id).is_some());
    handles.clear();
    assert!(handles.get(&d2.handle_id).is_none());

    // Enforce handle cap.
    for _ in 0..MAX_FS_HANDLES {
        handles
            .mint("cap", &file, HandleKind::File, false, None)
            .unwrap();
    }
    assert!(handles
        .mint("cap", &file, HandleKind::File, false, None)
        .is_err());
}

#[test]
fn resolve_in_handle_enforces_containment_and_hazards() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let sub = root.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let nested = sub.join("ok.txt");
    fs::write(&nested, "ok").unwrap();
    let secret = outside.path().join("secret.txt");
    fs::write(&secret, "secret").unwrap();

    let file_entry = FsHandleEntry {
        plugin_id: "p1".into(),
        root: nested.clone(),
        kind: HandleKind::File,
        writable: false,
    };
    assert_eq!(resolve_in_handle(&file_entry, None, false).unwrap(), nested);
    assert!(resolve_in_handle(&file_entry, Some("other.txt"), false).is_err());

    let dir_entry = FsHandleEntry {
        plugin_id: "p1".into(),
        root: root.clone(),
        kind: HandleKind::Dir,
        writable: true,
    };
    assert_eq!(
        resolve_in_handle(&dir_entry, Some("sub/ok.txt"), false).unwrap(),
        nested
    );
    assert!(resolve_in_handle(&dir_entry, Some("../secret.txt"), false).is_err());
    assert!(resolve_in_handle(&dir_entry, Some("sub/../../secret.txt"), false).is_err());
    assert!(resolve_in_handle(&dir_entry, Some("/etc/passwd"), false).is_err());
    assert!(resolve_in_handle(&dir_entry, Some("CON.txt"), true).is_err());
    assert!(resolve_in_handle(&dir_entry, Some("a:ads"), true).is_err());
    assert!(resolve_in_handle(&dir_entry, Some("trail."), true).is_err());

    // Valid new file target for write.
    assert_eq!(
        resolve_in_handle(&dir_entry, Some("sub/new.txt"), true).unwrap(),
        sub.join("new.txt")
    );

    #[cfg(unix)]
    {
        let link = root.join("escape");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        assert!(resolve_in_handle(&dir_entry, Some("escape"), false).is_err());
        assert!(resolve_in_handle(&dir_entry, Some("escape"), true).is_err());
    }
}

#[cfg(unix)]
#[test]
fn a_write_keeps_the_permissions_of_the_picked_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    for want in [0o600, 0o755] {
        let file = dir.path().join(format!("f{want:o}"));
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(want)).unwrap();
        replace_picked_file(&file, b"new").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "new");
        assert_eq!(mode(&file), want);
    }
    let fresh = dir.path().join("fresh");
    replace_picked_file(&fresh, b"hi").unwrap();
    assert_eq!(fs::read_to_string(&fresh).unwrap(), "hi");
    // A folder in the way fails the rename; the temp file goes with it.
    let folder = dir.path().join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("x"), "x").unwrap();
    assert!(replace_picked_file(&folder, b"hi").is_err());
    let names = fs::read_dir(dir.path()).unwrap().flatten();
    assert!(!names
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .any(|n| n.starts_with(".jasper-plugin-")));
}
