use super::*;

#[test]
fn wire_header_round_trips() {
    let h = WireHeader {
        argv: vec!["jasper".into(), "file=Welcome.md".into()],
        tty: false,
        cwd: "/tmp".into(),
    };
    let s = serde_json::to_string(&h).unwrap();
    let back: WireHeader = serde_json::from_str(&s).unwrap();
    assert_eq!(back.argv, h.argv);
    assert!(!back.tty);
    assert_eq!(back.cwd, "/tmp");
}

#[test]
fn wire_header_defaults_missing_fields() {
    // Forward-compat: tty/cwd default when absent.
    let h: WireHeader = serde_json::from_str(r#"{"argv":["jasper"]}"#).unwrap();
    assert_eq!(h.argv, vec!["jasper".to_owned()]);
    assert!(!h.tty);
    assert_eq!(h.cwd, "");
}

#[cfg(unix)]
#[test]
fn socket_path_is_under_home_or_xdg() {
    let p = socket_path();
    let s = p.to_string_lossy();
    // On macOS it must be under HOME and skip XDG.
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        assert!(s.starts_with(&home), "macOS socket must be under HOME: {s}");
        assert!(s.ends_with(".jasper-cli.sock"));
    }
    #[cfg(not(target_os = "macos"))]
    {
        assert!(s.ends_with(".jasper-cli.sock"));
    }
}

#[tokio::test]
async fn read_header_parses_one_line() {
    let payload = b"{\"argv\":[\"jasper\",\"file=x.md\"],\"tty\":false,\"cwd\":\"/tmp\"}\n";
    let mut cursor = std::io::Cursor::new(payload.to_vec());
    let (h, trailing) = read_header(&mut cursor).await.unwrap();
    assert_eq!(h.argv, vec!["jasper".to_owned(), "file=x.md".into()]);
    assert_eq!(h.cwd, "/tmp");
    assert!(trailing.is_empty());
}

#[tokio::test]
async fn read_header_returns_trailing_bytes_sent_with_header() {
    // A client sending header + first keystrokes in one write (interactive
    // TUI, EH-0009) must get those bytes back, not have them silently
    // swallowed by the internal BufReader.
    let payload = b"{\"argv\":[\"jasper\"],\"tty\":true,\"cwd\":\"/tmp\"}\nhi";
    let mut cursor = std::io::Cursor::new(payload.to_vec());
    let (h, trailing) = read_header(&mut cursor).await.unwrap();
    assert!(h.tty);
    assert_eq!(trailing, b"hi");
}

#[tokio::test]
async fn read_header_eof_before_newline_is_err() {
    let mut cursor = std::io::Cursor::new(Vec::<u8>::new());
    let r = read_header(&mut cursor).await;
    assert!(matches!(r, Err(FramingError::Eof)));
}

#[tokio::test]
async fn read_header_non_utf8_is_err() {
    // 0xff is invalid UTF-8.
    let payload = b"\xff\n";
    let mut cursor = std::io::Cursor::new(payload.to_vec());
    let r = read_header(&mut cursor).await;
    assert!(matches!(r, Err(FramingError::NonUtf8)));
}

#[tokio::test]
async fn read_header_invalid_json_is_err() {
    let payload = b"not json\n";
    let mut cursor = std::io::Cursor::new(payload.to_vec());
    let r = read_header(&mut cursor).await;
    assert!(matches!(r, Err(FramingError::InvalidJson(_))));
}

#[tokio::test]
async fn read_header_rejects_overlarge() {
    // 64 KiB+1 of 'a' then a newline.
    let mut payload = vec![b'a'; 64 * 1024 + 1];
    payload.push(b'\n');
    let mut cursor = std::io::Cursor::new(payload);
    let r = read_header(&mut cursor).await;
    assert!(matches!(r, Err(FramingError::HeaderTooLarge)));
}

#[test]
fn each_request_chooses_its_window_afresh() {
    use super::daemon::batch_target;
    // Vault B is in window `w2`; everything else goes to the focused window.
    let resolve = |name: &str, payload: &str| match (name, payload) {
        ("cli://open-vault", "\"b\"") => "w2".to_owned(),
        _ => "main".to_owned(),
    };
    let open_file = ("cli://open-file", "{}".to_owned());
    let to_b = [("cli://open-vault", "\"b\"".to_owned()), open_file.clone()];
    assert_eq!(batch_target(&to_b, resolve), "w2");
    assert_eq!(batch_target(&[open_file], resolve), "main");
    assert_eq!(batch_target(&[], resolve), "main");
}

#[test]
fn a_session_reads_the_settings_as_they_are_now() {
    use super::daemon::connection::session_config;
    use crate::config::{GlobalConfig, VaultEntry};
    let config = std::sync::Mutex::new(GlobalConfig {
        cli: true,
        ..Default::default()
    });
    assert!(session_config(&config).unwrap().vaults.is_empty());
    let added = VaultEntry {
        path: "/v/new".into(),
        ts: 0,
        open: false,
        temporary: false,
    };
    config.lock().unwrap().vaults.insert("new".into(), added);
    assert!(session_config(&config).unwrap().vaults.contains_key("new"));
    config.lock().unwrap().cli = false;
    assert!(session_config(&config).is_none());
}

#[cfg(unix)]
#[test]
fn install_symlink_replaces_only_a_jasper_link() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("jasper-app");
    std::fs::write(&exe, "bin").unwrap();
    let target = dir.path().join("jasper");

    // Left behind by an app that was moved or deleted.
    symlink("/gone/Jasper.app/Contents/MacOS/jasper", &target).unwrap();
    install_symlink(&exe, &target).unwrap();
    assert_eq!(std::fs::read_link(&target).unwrap(), exe);
    // A live one is replaced too.
    install_symlink(&exe, &target).unwrap();

    std::fs::remove_file(&target).unwrap();
    symlink("/gone/bin/other-tool", &target).unwrap();
    let err = install_symlink(&exe, &target).unwrap_err();
    assert!(err.contains("not a Jasper binary"), "{err}");
    assert!(target.symlink_metadata().unwrap().is_symlink());

    std::fs::remove_file(&target).unwrap();
    std::fs::write(&target, "mine").unwrap();
    let err = install_symlink(&exe, &target).unwrap_err();
    assert!(err.contains("not a symlink"), "{err}");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "mine");
}
