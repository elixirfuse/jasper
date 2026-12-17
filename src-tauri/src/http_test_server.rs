//! A loopback HTTP/1.1 server for the ureq call-site tests: one request per
//! connection, every request head recorded, the reply chosen by a closure.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

/// What the server sends back.
pub enum Reply {
    /// A complete response, sent as is.
    Raw(Vec<u8>),
    /// These headers, then body bytes until the client hangs up.
    Endless(Vec<u8>),
}

/// A response with `Content-Length` and `Connection: close` added.
pub fn response(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Reply {
    let mut out = format!("HTTP/1.1 {status} X\r\n");
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    ));
    let mut bytes = out.into_bytes();
    bytes.extend_from_slice(body);
    Reply::Raw(bytes)
}

/// A redirect to `location`.
pub fn redirect(location: &str) -> Reply {
    response(302, &[("Location", location)], b"")
}

/// Headers announcing no length, then a body that never ends.
pub fn endless() -> Reply {
    Reply::Endless(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec())
}

type Handler = dyn Fn(&str) -> Reply + Send + Sync;

pub struct TestServer {
    /// `http://127.0.0.1:<port>`, no trailing slash.
    pub base: String,
    heads: Arc<Mutex<Vec<String>>>,
}

impl TestServer {
    /// Serve `handler(path)` for every request.
    pub fn start(handler: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let heads = Arc::new(Mutex::new(Vec::new()));
        let handler: Arc<Handler> = Arc::new(handler);
        let recorded = Arc::clone(&heads);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                let (handler, recorded) = (Arc::clone(&handler), Arc::clone(&recorded));
                std::thread::spawn(move || serve(stream, &*handler, &recorded));
            }
        });
        Self { base, heads }
    }

    /// Every request head received so far, lowercased, in arrival order.
    pub fn heads(&self) -> Vec<String> {
        self.heads.lock().unwrap().clone()
    }
}

fn serve(mut stream: TcpStream, handler: &Handler, heads: &Mutex<Vec<String>>) {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => buf.push(byte[0]),
            _ => return,
        }
    }
    let head = String::from_utf8_lossy(&buf).to_ascii_lowercase();
    // Drain a request body so the client is not left writing into nothing.
    let length = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let _ = std::io::copy(&mut (&mut stream).take(length), &mut std::io::sink());
    let path = head.split(' ').nth(1).unwrap_or("/").to_owned();
    heads.lock().unwrap().push(head);
    match handler(&path) {
        Reply::Raw(bytes) => {
            let _ = stream.write_all(&bytes);
        }
        Reply::Endless(start) => {
            if stream.write_all(&start).is_err() {
                return;
            }
            let chunk = [b'x'; 64 * 1024];
            while stream.write_all(&chunk).is_ok() {}
        }
    }
}
