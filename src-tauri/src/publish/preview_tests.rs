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

#[tokio::test]
async fn preview_server_rejects_an_unbounded_request_line() {
    let tmp = tempdir().unwrap();
    std::fs::write(tmp.path().join("index.html"), "hi").unwrap();
    let handle = start_preview("s".into(), tmp.path().to_path_buf())
        .await
        .unwrap();
    let mut sock = TcpStream::connect(("127.0.0.1", handle.port))
        .await
        .unwrap();
    // 20 KiB with no newline: without the cap the server keeps buffering.
    sock.write_all(&vec![b'A'; 20 * 1024]).await.unwrap();
    let mut resp = String::new();
    // The server answers 400 and closes. Closing with unread input can reach
    // the client as a reset that eats the 400, so only require that the
    // connection ENDS well inside the 10 s connection timeout.
    let read = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        sock.read_to_string(&mut resp),
    )
    .await
    .expect("server must stop reading an over-long line, not keep buffering");
    assert!(
        read.is_err() || resp.is_empty() || resp.starts_with("HTTP/1.1 400"),
        "got {resp:?}"
    );
}

#[tokio::test]
async fn preview_stop_wins_while_every_permit_is_held() {
    let tmp = tempdir().unwrap();
    std::fs::write(tmp.path().join("index.html"), "hi").unwrap();
    let handle = start_preview("s".into(), tmp.path().to_path_buf())
        .await
        .unwrap();
    let port = handle.port;
    // Idle clients hold all 16 permits, plus one more waiting.
    let mut idle = Vec::new();
    for _ in 0..=MAX_CONCURRENT_CONNS {
        idle.push(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    }
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    handle.stop();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    // The accept loop ended and dropped the listener: no new connections.
    assert!(
        TcpStream::connect(("127.0.0.1", port)).await.is_err(),
        "listener still alive after stop"
    );
    drop(idle);
}
