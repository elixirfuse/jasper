//! A WebDAV share as an [`ObjectStore`]: the remote for anyone with hosted
//! file storage that speaks WebDAV (Nextcloud, ownCloud, NAS boxes, Box,
//! Apache `mod_dav`, `rclone serve webdav`).
//!
//! Every request is built from a validated key and goes to the one host the
//! user named. A redirect is never followed, because that is where a
//! credential would travel to a host nobody named. Every response body is
//! read through a cap, and a folder listing, a document the server writes, is
//! read by [`super::webdav_xml`].

use std::collections::BTreeSet;
use std::io::Read;
use std::sync::Mutex;
use std::time::Duration;

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use ureq::http::request::Builder as RequestBuilder;
use ureq::http::Request;

use super::object::MAX_OBJECT_BYTES;
use super::store::{ensure_key, ensure_prefix, Fetched, ObjectInfo, ObjectStore, StoreError};
use super::webdav_xml;
use crate::protocol::percent_decode_path;

/// A folder listing is never larger than this. One entry is a few hundred
/// bytes, and the engine lists one folder of one device at a time.
const MAX_LIST_BYTES: u64 = 16 * 1024 * 1024;
/// The three properties a listing needs, and nothing else.
const PROPS: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
<d:propfind xmlns:d=\"DAV:\"><d:prop><d:getetag/><d:getcontentlength/>\
<d:resourcetype/></d:prop></d:propfind>";
/// Everything but the unreserved characters of a path segment.
const ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub struct WebDavStore {
    agent: ureq::Agent,
    /// The share as the user gave it, always ending in `/`.
    base: String,
    /// The share's path, decoded: where a listing is read against when the
    /// server reports nothing better.
    root: String,
    username: String,
    /// Only ever sent to `base`. The type deliberately has no `Debug`.
    password: String,
    max_bytes: usize,
    /// Folders this session made or found on the way to a write, so that a
    /// new file costs one folder request and not one per level.
    made: Mutex<BTreeSet<String>>,
}

/// A response body still being read.
struct Opened {
    reader: Box<dyn Read + Send>,
    etag: Option<String>,
}

type Response = ureq::http::Response<ureq::Body>;

fn io(error: impl std::fmt::Display) -> StoreError {
    StoreError::Io(error.to_string())
}

impl WebDavStore {
    /// A store for the share at `url`. The address has been validated by
    /// [`super::state::RemoteConfig::normalize`]; the transport rule is
    /// checked again here, because it is the one that keeps a password off a
    /// cleartext connection: `https`, or `http` to this machine.
    pub fn open(url: &str, username: &str, password: &str) -> Result<Self, StoreError> {
        let parsed =
            tauri::Url::parse(url).map_err(|_| io("the WebDAV address is not a valid URL"))?;
        let loopback = matches!(
            parsed.host_str(),
            Some("localhost") | Some("127.0.0.1") | Some("[::1]")
        );
        let plain = parsed.scheme() == "http";
        if parsed.scheme() != "https" && !(plain && loopback) {
            return Err(io(
                "WebDAV remotes must use https:// (http:// is allowed on localhost only)",
            ));
        }
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(io(
                "the WebDAV address must not contain a query or fragment",
            ));
        }
        let mut root = percent_decode_path(parsed.path());
        if !root.ends_with('/') {
            root.push('/');
        }
        let config = crate::http_agent::config()
            .https_only(!plain)
            // Never followed: a redirect comes back as a response.
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(10)))
            // Per read, not in total: a large file may take a while, a silent
            // server fails here.
            .timeout_per_read(Some(Duration::from_secs(60)))
            .user_agent(concat!("Jasper/", env!("CARGO_PKG_VERSION")))
            // Every status is read by the method that asked.
            .http_status_as_error(false)
            // PROPFIND and MKCOL.
            .allow_non_standard_methods(true)
            .build();
        let agent = ureq::Agent::new_with_config(config);
        Ok(Self {
            agent,
            base: format!("{}/", parsed.as_str().trim_end_matches('/')),
            root,
            username: username.to_owned(),
            password: password.to_owned(),
            max_bytes: MAX_OBJECT_BYTES,
            made: Mutex::new(BTreeSet::new()),
        })
    }

    /// Whether the share exists and opens with these credentials. The connect
    /// step calls this before anything is written.
    pub fn probe(&self) -> Result<(), StoreError> {
        let request = self.request("PROPFIND", &self.base).header("Depth", "0");
        let response = self.send(request, Some(PROPS.as_bytes()))?;
        match response.status().as_u16() {
            207 => Ok(()),
            status => Err(unexpected(status, &response)),
        }
    }

    fn request(&self, method: &str, url: &str) -> RequestBuilder {
        let mut request = Request::builder().method(method).uri(url);
        if !self.username.is_empty() {
            let credentials = basic(&self.username, &self.password);
            request = request.header("Authorization", format!("Basic {credentials}"));
        }
        request
    }

    /// Send a request and return its response whatever the status. Only a
    /// failure to reach the server is an error here.
    fn send(&self, request: RequestBuilder, body: Option<&[u8]>) -> Result<Response, StoreError> {
        let sent = match body {
            Some(bytes) => self.agent.run(request.body(bytes).map_err(io)?),
            None => self.agent.run(request.body(()).map_err(io)?),
        };
        sent.map_err(io)
    }

    fn url(&self, key: &str) -> String {
        let mut url = self.base.clone();
        for (at, segment) in key.split('/').enumerate() {
            if at > 0 {
                url.push('/');
            }
            url.push_str(&utf8_percent_encode(segment, ESCAPE).to_string());
        }
        url
    }

    /// A `GET` that is `None` only for a missing object. With `len`, the
    /// server may send the whole object anyway; the caller then reads what it
    /// needs and the rest of the connection is dropped.
    fn open_object(&self, key: &str, len: Option<usize>) -> Result<Option<Opened>, StoreError> {
        let mut request = self.request("GET", &self.url(key));
        if let Some(len) = len.filter(|len| *len > 0) {
            request = request.header("Range", format!("bytes=0-{}", len - 1));
        }
        let response = self.send(request, None)?;
        match response.status().as_u16() {
            200 | 206 => {
                let etag = response
                    .headers()
                    .get("ETag")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                let reader = Box::new(response.into_body().into_reader());
                Ok(Some(Opened { reader, etag }))
            }
            404 => Ok(None),
            status => Err(unexpected(status, &response)),
        }
    }

    /// Make the folders on the way to `key` that this session has not made
    /// or found yet. Asked for a path it already made, it starts over: a
    /// folder has gone missing from the share since.
    fn make_path(&self, key: &str) -> Result<(), StoreError> {
        let path: Vec<String> = key
            .match_indices('/')
            .map(|(at, _)| key[..=at].to_owned())
            .collect();
        let known = self.made.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut missing: Vec<String> = path
            .iter()
            .filter(|dir| !known.contains(*dir))
            .cloned()
            .collect();
        if missing.is_empty() {
            self.made.lock().unwrap_or_else(|e| e.into_inner()).clear();
            missing = path;
        }
        for dir in missing {
            let response = self.send(self.request("MKCOL", &self.url(&dir)), None)?;
            let status = response.status().as_u16();
            match status {
                // Created, or there already.
                200 | 201 | 204 | 405 => {}
                401 | 403 => return Err(StoreError::Unauthorized),
                // A redirect or a missing share mean what they always mean.
                301 | 302 | 303 | 307 | 308 | 404 => return Err(unexpected(status, &response)),
                _ => {
                    return Err(io(format!(
                        "the server would not create the folder ({status} {})",
                        reason(&response)
                    )))
                }
            }
            self.made
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(dir);
        }
        Ok(())
    }

    /// The files directly inside `prefix`, from a `Depth: 1` answer.
    fn children(&self, prefix: &str, entries: &[webdav_xml::Entry]) -> Vec<ObjectInfo> {
        let hrefs: Vec<(&str, &webdav_xml::Entry)> = entries
            .iter()
            .map(|entry| (entry.href.as_str(), entry))
            .collect();
        // The folder asked for is the shortest path in the answer: with
        // depth 1 everything else is inside it. Reading the children against
        // that path rather than against the address keeps a reverse proxy
        // working that shows the share under another path than it reports.
        let folder = hrefs
            .iter()
            .filter(|(_, entry)| entry.collection)
            .filter_map(|(href, _)| href_path(href))
            .min_by_key(String::len)
            .map(|href| format!("{}/", href.trim_end_matches('/')))
            .unwrap_or_else(|| format!("{}{}", self.root, prefix));
        hrefs
            .into_iter()
            .filter(|(_, entry)| !entry.collection)
            .filter_map(|(href, entry)| {
                let name = href_path(href)?.strip_prefix(&folder)?.to_owned();
                (!name.is_empty() && !name.contains('/')).then(|| ObjectInfo {
                    key: format!("{prefix}{name}"),
                    size: entry.size.unwrap_or(0),
                    etag: entry.etag.clone(),
                })
            })
            .collect()
    }
}

/// The user and the password as the `Basic` scheme carries them: one Base64
/// of `user:password`.
fn basic(user: &str, password: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for triple in format!("{user}:{password}").as_bytes().chunks(3) {
        let value = (u32::from(triple[0]) << 16)
            | (u32::from(triple.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(triple.get(2).copied().unwrap_or(0));
        for shift in [18, 12, 6, 0] {
            let padded = (triple.len() == 1 && shift <= 6) || (triple.len() == 2 && shift == 0);
            out.push(if padded {
                '='
            } else {
                ALPHABET[(value >> shift & 63) as usize] as char
            });
        }
    }
    out
}

/// The path a listing's `href` names, decoded: an absolute address or a path.
fn href_path(href: &str) -> Option<String> {
    let path = if href.contains("://") {
        tauri::Url::parse(href).ok()?.path().to_owned()
    } else {
        href.split(['?', '#']).next()?.to_owned()
    };
    Some(percent_decode_path(&path))
}

/// What a status the method was not written for means.
fn unexpected(status: u16, response: &Response) -> StoreError {
    match status {
        401 | 403 => StoreError::Unauthorized,
        404 => StoreError::NotFound,
        301 | 302 | 303 | 307 | 308 => {
            io("the server asked to redirect elsewhere; credentials only go to the address given")
        }
        status => io(format!("the server answered {status} {}", reason(response))),
    }
}

/// At most `max` bytes; one more is an error, never a truncated object that
/// looks whole.
fn read_capped(reader: impl Read, max: u64) -> Result<Vec<u8>, StoreError> {
    let mut bytes = Vec::new();
    reader.take(max + 1).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() as u64 > max {
        Err(StoreError::TooLarge)
    } else {
        Ok(bytes)
    }
}

/// The first `max` bytes and no more.
fn read_prefix(reader: impl Read, max: u64) -> Result<Vec<u8>, StoreError> {
    let mut bytes = Vec::new();
    reader.take(max).read_to_end(&mut bytes).map_err(io)?;
    Ok(bytes)
}

/// The standard reason phrase. ureq 3 does not keep the server's own text.
fn reason(response: &Response) -> &'static str {
    response.status().canonical_reason().unwrap_or("")
}

fn written(status: u16, response: &Response) -> Result<(), StoreError> {
    match status {
        200 | 201 | 202 | 204 => Ok(()),
        status => Err(unexpected(status, response)),
    }
}

impl ObjectStore for WebDavStore {
    fn get(&self, key: &str) -> Result<Option<Fetched>, StoreError> {
        ensure_key(key)?;
        let Some(opened) = self.open_object(key, None)? else {
            return Ok(None);
        };
        let bytes = read_capped(opened.reader, self.max_bytes as u64)?;
        Ok(Some(Fetched {
            bytes,
            etag: opened.etag,
        }))
    }

    fn get_head(&self, key: &str, len: usize) -> Result<Option<Vec<u8>>, StoreError> {
        ensure_key(key)?;
        let Some(opened) = self.open_object(key, Some(len))? else {
            return Ok(None);
        };
        read_prefix(opened.reader, len as u64).map(Some)
    }

    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), StoreError> {
        ensure_key(key)?;
        if bytes.len() > self.max_bytes {
            return Err(StoreError::TooLarge);
        }
        // The folder may not exist yet, and a write into it would be refused.
        let folder = key
            .rsplit_once('/')
            .map_or(String::new(), |(head, _)| format!("{head}/"));
        if !self
            .made
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&folder)
        {
            self.make_path(key)?;
        }
        let response = self.send(self.request("PUT", &self.url(key)), Some(bytes))?;
        if response.status().as_u16() != 409 {
            self.made
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(folder);
            return written(response.status().as_u16(), &response);
        }
        // A folder that was there is gone: make the whole path and write once more.
        drop(response);
        self.made.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.make_path(key)?;
        let response = self.send(self.request("PUT", &self.url(key)), Some(bytes))?;
        if response.status().as_u16() == 409 {
            return Err(io("the server would not create the folder"));
        }
        written(response.status().as_u16(), &response)
    }

    fn delete(&self, key: &str) -> Result<(), StoreError> {
        ensure_key(key)?;
        let response = self.send(self.request("DELETE", &self.url(key)), None)?;
        if response.status().as_u16() == 404 {
            return Ok(());
        }
        written(response.status().as_u16(), &response)
    }

    fn list(&self, prefix: &str) -> Result<Vec<ObjectInfo>, StoreError> {
        ensure_prefix(prefix)?;
        let request = self
            .request("PROPFIND", &self.url(prefix))
            .header("Depth", "1")
            .header("Content-Type", "application/xml; charset=utf-8");
        let response = self.send(request, Some(PROPS.as_bytes()))?;
        match response.status().as_u16() {
            207 => {}
            // Nothing was ever written under this folder.
            404 => return Ok(Vec::new()),
            status => return Err(unexpected(status, &response)),
        }
        let body = read_capped(response.into_body().into_reader(), MAX_LIST_BYTES)?;
        let entries = webdav_xml::parse(&body).map_err(io)?;
        Ok(self.children(prefix, &entries))
    }
}

#[cfg(test)]
#[path = "webdav_tests.rs"]
mod tests;
