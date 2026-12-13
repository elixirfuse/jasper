//! A small WebDAV server on loopback for the tests: files in a map, the
//! methods the store uses, and the quirks real servers have.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

const ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub struct DavServer {
    /// The share's address.
    pub url: String,
    port: u16,
    state: Arc<State>,
}

#[derive(Default)]
pub struct Options {
    /// Answer only to this `user`, `password`, sent as Basic auth.
    pub auth: Option<(String, String)>,
    /// Send the whole object where only the first bytes were asked for.
    pub ignore_range: bool,
    /// Leave the revision token out of listings, as a few servers do.
    pub omit_etag: bool,
    /// Answer every request with a redirect somewhere else.
    pub redirect: bool,
    /// Fail this many writes with a server error, as an outage would.
    pub fail_puts: usize,
    /// Never let a folder be created.
    pub refuse_mkcol: bool,
    /// Report listings under this path instead of the real one, as a reverse
    /// proxy does when it shows the share under another address.
    pub reported_root: Option<String>,
}

#[derive(Default)]
struct State {
    options: Mutex<Options>,
    /// Files by key, each with the number that became its revision token.
    files: Mutex<BTreeMap<String, (Vec<u8>, usize)>>,
    /// Folders by key, ending in `/`; the share itself is the empty key.
    folders: Mutex<BTreeSet<String>>,
    /// `METHOD /path`, in the order they arrived.
    requests: Mutex<Vec<String>>,
    writes: AtomicUsize,
    stopped: AtomicBool,
}

impl DavServer {
    pub fn start(options: Options) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(State {
            options: Mutex::new(options),
            folders: Mutex::new(BTreeSet::from([String::new()])),
            ..State::default()
        });
        let served = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if served.stopped.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { break };
                let state = Arc::clone(&served);
                std::thread::spawn(move || serve(&mut stream, &state));
            }
        });
        Self {
            url: format!("http://127.0.0.1:{port}/dav"),
            port,
            state,
        }
    }

    pub fn options(&self) -> std::sync::MutexGuard<'_, Options> {
        self.state.options.lock().unwrap()
    }

    pub fn requests(&self) -> Vec<String> {
        self.state.requests.lock().unwrap().clone()
    }

    /// Put a file straight into the share, as if another device had.
    pub fn seed(&self, key: &str, bytes: &[u8]) {
        let count = self.state.writes.fetch_add(1, Ordering::SeqCst);
        self.state
            .files
            .lock()
            .unwrap()
            .insert(key.to_owned(), (bytes.to_vec(), count));
        let mut folders = self.state.folders.lock().unwrap();
        for (at, _) in key.match_indices('/') {
            folders.insert(key[..=at].to_owned());
        }
    }

    pub fn text(&self, key: &str) -> Option<String> {
        self.state
            .files
            .lock()
            .unwrap()
            .get(key)
            .map(|(bytes, _)| String::from_utf8_lossy(bytes).into_owned())
    }

    pub fn keys(&self) -> Vec<String> {
        self.state.files.lock().unwrap().keys().cloned().collect()
    }
}

impl Drop for DavServer {
    fn drop(&mut self) {
        self.state.stopped.store(true, Ordering::SeqCst);
        // One connection, to wake the loop so it sees it is stopped.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// One request as it arrived.
struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn serve(stream: &mut TcpStream, state: &State) {
    let Some(request) = read_request(stream) else {
        return;
    };
    let Request {
        method,
        target,
        headers,
        body,
    } = request;
    let path = crate::protocol::percent_decode_path(target.split('?').next().unwrap_or(""));
    state
        .requests
        .lock()
        .unwrap()
        .push(format!("{method} {path}"));
    let key = path
        .strip_prefix("/dav")
        .unwrap_or("")
        .trim_start_matches('/')
        .to_owned();
    let (status, extra, body) = route(state, &method, &key, &headers, &body);
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n",
        reason(status),
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&body);
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        206 => "Partial Content",
        207 => "Multi-Status",
        301 => "Moved Permanently",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    let head_end = loop {
        if let Some(at) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break at + 4;
        }
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        bytes.extend_from_slice(&buffer[..read]);
        if bytes.len() > 1024 * 1024 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&bytes[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?.to_owned(), first.next()?.to_owned());
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            line.split_once(':')
                .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
        })
        .collect();
    let length = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    while bytes.len() < head_end + length {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
    Some(Request {
        method,
        target,
        headers,
        body: bytes[head_end..head_end + length].to_vec(),
    })
}

/// The folder a key sits in: `notes/` for `notes/a.md`, the share for `a.md`.
fn parent(key: &str) -> String {
    key.rsplit_once('/')
        .map_or(String::new(), |(head, _)| format!("{head}/"))
}

fn header<'h>(headers: &'h [(String, String)], name: &str) -> Option<&'h str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn route(
    state: &State,
    method: &str,
    key: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> (u16, String, Vec<u8>) {
    let mut options = state.options.lock().unwrap();
    if let Some((user, password)) = &options.auth {
        let credentials =
            base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        if header(headers, "authorization") != Some(format!("Basic {credentials}").as_str()) {
            return (
                401,
                "WWW-Authenticate: Basic realm=\"dav\"\r\n".into(),
                Vec::new(),
            );
        }
    }
    if options.redirect {
        return (
            301,
            "Location: http://127.0.0.1:9/elsewhere/\r\n".into(),
            Vec::new(),
        );
    }
    let mut files = state.files.lock().unwrap();
    let mut folders = state.folders.lock().unwrap();
    match method {
        "PUT" => {
            if options.fail_puts > 0 {
                options.fail_puts -= 1;
                return (503, String::new(), b"try again".to_vec());
            }
            if !folders.contains(&parent(key)) {
                return (409, String::new(), Vec::new());
            }
            let count = state.writes.fetch_add(1, Ordering::SeqCst);
            files.insert(key.to_owned(), (body.to_vec(), count));
            (201, String::new(), Vec::new())
        }
        "MKCOL" => {
            // A trailing slash names the same folder.
            let key = key.trim_end_matches('/');
            let folder = format!("{key}/");
            if options.refuse_mkcol {
                return (409, String::new(), Vec::new());
            }
            if folders.contains(&folder) {
                return (405, String::new(), Vec::new());
            }
            // A folder can only be made inside one that exists, which is
            // what makes the store create them from the top down.
            if !folders.contains(&parent(key)) {
                return (409, String::new(), Vec::new());
            }
            folders.insert(folder);
            (201, String::new(), Vec::new())
        }
        "GET" => match files.get(key) {
            Some((bytes, count)) => {
                let etag = format!("ETag: \"{}\"\r\nAccept-Ranges: bytes\r\n", count + 1);
                let range = header(headers, "range")
                    .and_then(|value| value.strip_prefix("bytes=0-"))
                    .and_then(|end| end.parse::<usize>().ok());
                match range {
                    Some(end) if !options.ignore_range && end < bytes.len() => {
                        let extra =
                            format!("{etag}Content-Range: bytes 0-{end}/{}\r\n", bytes.len());
                        (206, extra, bytes[..=end].to_vec())
                    }
                    _ => (200, etag, bytes.clone()),
                }
            }
            None => (404, String::new(), Vec::new()),
        },
        "DELETE" => match files.remove(key) {
            Some(_) => (204, String::new(), Vec::new()),
            None => (404, String::new(), Vec::new()),
        },
        "PROPFIND" => {
            let folder = if key.is_empty() || key.ends_with('/') {
                key.to_owned()
            } else if files.contains_key(key) {
                return (
                    207,
                    String::new(),
                    listing(&options, &files, &[key.to_owned()]),
                );
            } else {
                return (404, String::new(), Vec::new());
            };
            if !folders.contains(&folder) {
                return (404, String::new(), Vec::new());
            }
            let mut listed = vec![folder.clone()];
            if header(headers, "depth") == Some("1") {
                listed.extend(
                    files
                        .keys()
                        .filter(|file| inside(file, &folder, false))
                        .cloned(),
                );
                listed.extend(
                    folders
                        .iter()
                        .filter(|dir| inside(dir, &folder, true))
                        .cloned(),
                );
            }
            (207, String::new(), listing(&options, &files, &listed))
        }
        _ => (
            405,
            "Allow: OPTIONS, GET, PUT, DELETE, PROPFIND, MKCOL\r\n".into(),
            Vec::new(),
        ),
    }
}

/// Whether `key` sits directly inside `folder`.
fn inside(key: &str, folder: &str, is_folder: bool) -> bool {
    key.strip_prefix(folder).is_some_and(|rest| {
        let name = if is_folder {
            rest.trim_end_matches('/')
        } else {
            rest
        };
        !name.is_empty() && !name.contains('/')
    })
}

/// One `multistatus` document for the resources named, all answering `200`.
fn listing(
    options: &Options,
    files: &BTreeMap<String, (Vec<u8>, usize)>,
    listed: &[String],
) -> Vec<u8> {
    let root = options
        .reported_root
        .clone()
        .unwrap_or_else(|| "/dav".to_owned());
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:multistatus xmlns:D=\"DAV:\">\n",
    );
    for key in listed {
        let encoded = key
            .split('/')
            .map(|segment| utf8_percent_encode(segment, ESCAPE).to_string())
            .collect::<Vec<_>>()
            .join("/");
        out.push_str(" <D:response>\n  <D:href>");
        out.push_str(&format!("{}/{}", root.trim_end_matches('/'), encoded));
        out.push_str("</D:href>\n  <D:propstat>\n   <D:prop>\n");
        if key.is_empty() || key.ends_with('/') {
            out.push_str("    <D:resourcetype><D:collection/></D:resourcetype>\n");
        } else if let Some((bytes, count)) = files.get(key) {
            out.push_str("    <D:resourcetype/>\n");
            if !options.omit_etag {
                out.push_str(&format!("    <D:getetag>\"{}\"</D:getetag>\n", count + 1));
            }
            out.push_str(&format!(
                "    <D:getcontentlength>{}</D:getcontentlength>\n",
                bytes.len()
            ));
        }
        out.push_str("   </D:prop>\n   <D:status>HTTP/1.1 200 OK</D:status>\n  </D:propstat>\n </D:response>\n");
    }
    out.push_str("</D:multistatus>\n");
    out.into_bytes()
}
