use super::*;
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn preview_server_serves_index_and_blocks_traversal_and_manifest() {
    let tmp = tempdir().unwrap();
    let out = tmp.path().join("site");
    let secret = tmp.path().join("secret.txt");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("index.html"), "<h1>Hello Preview</h1>").unwrap();
    std::fs::write(out.join(".jasper-publish-manifest.json"), "{}").unwrap();
    std::fs::write(&secret, "top-secret").unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret, out.join("escape.txt")).unwrap();

    let handle = start_preview("site1".into(), out.clone()).await.unwrap();
    let addr = format!("127.0.0.1:{}", handle.port);

    // 1. Valid request returns 200 + nosniff
    let mut sock = TcpStream::connect(&addr).await.unwrap();
    sock.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut resp = String::new();
    sock.read_to_string(&mut resp).await.unwrap();
    assert!(resp.starts_with("HTTP/1.1 200 OK"));
    assert!(resp.contains("X-Content-Type-Options: nosniff"));
    assert!(resp.contains("Hello Preview"));

    // 2. Traversal blocked
    let mut sock = TcpStream::connect(&addr).await.unwrap();
    sock.write_all(b"GET /../secret.txt HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut resp = String::new();
    sock.read_to_string(&mut resp).await.unwrap();
    assert!(resp.starts_with("HTTP/1.1 403"));

    // 3. Manifest metadata blocked
    let mut sock = TcpStream::connect(&addr).await.unwrap();
    sock.write_all(b"GET /.jasper-publish-manifest.json HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut resp = String::new();
    sock.read_to_string(&mut resp).await.unwrap();
    assert!(resp.starts_with("HTTP/1.1 403"));

    // 4. Symlink escape blocked
    #[cfg(unix)]
    {
        let mut sock = TcpStream::connect(&addr).await.unwrap();
        sock.write_all(b"GET /escape.txt HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut resp = String::new();
        sock.read_to_string(&mut resp).await.unwrap();
        assert!(resp.starts_with("HTTP/1.1 403"));
    }

    handle.stop();
}

#[tokio::test]
async fn preview_server_validates_host_header_and_size_cap() {
    let tmp = tempdir().unwrap();
    let out = tmp.path().join("site");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("index.html"), "<h1>OK</h1>").unwrap();

    let handle = start_preview("site2".into(), out).await.unwrap();
    let addr = format!("127.0.0.1:{}", handle.port);

    // Foreign Host rejected (DNS rebinding guard)
    let mut sock = TcpStream::connect(&addr).await.unwrap();
    sock.write_all(b"GET / HTTP/1.1\r\nHost: evil.example\r\n\r\n")
        .await
        .unwrap();
    let mut resp = String::new();
    sock.read_to_string(&mut resp).await.unwrap();
    assert!(resp.starts_with("HTTP/1.1 403"), "got {resp}");

    // Missing Host rejected with 400
    let mut sock = TcpStream::connect(&addr).await.unwrap();
    sock.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    let mut resp = String::new();
    sock.read_to_string(&mut resp).await.unwrap();
    assert!(resp.starts_with("HTTP/1.1 400"), "got {resp}");

    // Duplicate Host rejected with 400
    let mut sock = TcpStream::connect(&addr).await.unwrap();
    sock.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut resp = String::new();
    sock.read_to_string(&mut resp).await.unwrap();
    assert!(resp.starts_with("HTTP/1.1 400"), "got {resp}");

    // Valid loopback Host with port succeeds
    for host in [
        format!("127.0.0.1:{}", handle.port),
        format!("localhost:{}", handle.port),
    ] {
        let mut sock = TcpStream::connect(&addr).await.unwrap();
        sock.write_all(format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut resp = String::new();
        sock.read_to_string(&mut resp).await.unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "{host}: {resp}");
    }

    handle.stop();
}

#[test]
fn host_and_size_helpers_reject_invalid_inputs() {
    assert!(is_valid_loopback_host("[::1]:8080", 8080));
    assert!(!is_valid_loopback_host("localhost:9999", 8080));
    assert!(!is_valid_loopback_host("localhost.evil.com", 8080));
    assert!(!is_valid_loopback_host("", 8080));
    assert!(check_preview_file_size(MAX_PREVIEW_FILE_BYTES, MAX_PREVIEW_FILE_BYTES).is_ok());
    assert_eq!(
        check_preview_file_size(MAX_PREVIEW_FILE_BYTES + 1, MAX_PREVIEW_FILE_BYTES),
        Err(413)
    );
}
