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

#[test]
fn path_needs_entry_detects_presence_and_absence() {
    let path = r"C:\Windows\System32;C:\Program Files\Jasper;C:\Users\me\bin";
    // Already present (exact match) -> no entry needed.
    assert!(!path_needs_entry(path, r"C:\Program Files\Jasper"));
    // Case-insensitive match (Windows paths are case-insensitive).
    assert!(!path_needs_entry(path, r"c:\program files\jasper"));
    // Trailing separator on either side is tolerated.
    assert!(!path_needs_entry(path, r"C:\Program Files\Jasper\"));
    assert!(!path_needs_entry(
        r"C:\Windows\System32;C:\Program Files\Jasper\",
        r"C:\Program Files\Jasper"
    ));
    // Not present -> needs the entry added.
    assert!(path_needs_entry(path, r"C:\Program Files\OtherApp"));
    // Empty PATH always needs the entry.
    assert!(path_needs_entry("", r"C:\Program Files\Jasper"));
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
