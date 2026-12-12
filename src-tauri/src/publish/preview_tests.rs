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
