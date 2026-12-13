//! The WebDAV backend against a server on loopback.

use std::net::TcpStream;

use super::super::dav_server::{DavServer, Options};
use super::super::harness::{round_trip, Device};
use super::super::store::ObjectStore;
use super::*;

const INDEX: &str = "jasper-sync/devices/0123456789abcdef.json";
const DEEP: &str =
    "jasper-sync/devices/0123456789abcdef/v/pk-0123456789abcdef/01ARZ3NDEKTSV4RRFFQ69G5FAV";

fn share(options: Options) -> (DavServer, WebDavStore) {
    let server = DavServer::start(options);
    let store = WebDavStore::open(&format!("{}/", server.url), "", "").unwrap();
    (server, store)
}

#[test]
fn objects_round_trip_through_a_share() {
    let (server, store) = share(Options::default());
    store.probe().unwrap();
    assert_eq!(store.get("notes/a.md").unwrap(), None);
    assert!(
        store.list("notes/").unwrap().is_empty(),
        "a folder never written to is empty"
    );

    store.put("notes/a.md", b"first").unwrap();
    let read = store.get("notes/a.md").unwrap().unwrap();
    assert_eq!(read.bytes, b"first");
    assert!(read.etag.is_some());
    assert_eq!(server.text("notes/a.md").as_deref(), Some("first"));
    assert_eq!(store.get_head("notes/a.md", 2).unwrap().unwrap(), b"fi");
    assert_eq!(
        store.get_head("notes/a.md", 0).unwrap().unwrap(),
        Vec::<u8>::new()
    );
    // Past the end is the whole object.
    assert_eq!(store.get_head("notes/a.md", 50).unwrap().unwrap(), b"first");
    assert_eq!(store.get_head("notes/nowhere.md", 2).unwrap(), None);
    let listed = store.list("notes/").unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!((listed[0].key.as_str(), listed[0].size), ("notes/a.md", 5));
    assert_eq!(
        listed[0].etag, read.etag,
        "the listing names the revision a read carries"
    );

    store.delete("notes/a.md").unwrap();
    store.delete("notes/a.md").unwrap();
    assert_eq!(store.get("notes/a.md").unwrap(), None);
    assert!(store.list("notes/").unwrap().is_empty());
}

#[test]
fn names_keep_their_shape_on_the_way_out_and_back() {
    let (_server, store) = share(Options::default());
    for key in [
        "notes/caf\u{e9} a.md",
        "notes/100% & #1?.md",
        "notes/a+b=c.md",
        DEEP,
    ] {
        store.put(key, b"x").unwrap();
        assert_eq!(store.get(key).unwrap().unwrap().bytes, b"x", "{key}");
    }
    let listed: Vec<String> = store
        .list("notes/")
        .unwrap()
        .into_iter()
        .map(|info| info.key)
        .collect();
    assert_eq!(
        listed,
        [
            "notes/100% & #1?.md",
            "notes/a+b=c.md",
            "notes/caf\u{e9} a.md"
        ]
        .map(str::to_owned)
        .to_vec()
    );
    // Only files are listed; the folders among them are not descended into.
    assert!(store.list("").unwrap().is_empty());
    assert!(store.list("jasper-sync/devices/").unwrap().is_empty());
    assert!(store
        .list("jasper-sync/devices/0123456789abcdef/")
        .unwrap()
        .is_empty());
    assert!(store
        .list("jasper-sync/devices/0123456789abcdef/v/")
        .unwrap()
        .is_empty());
    let listed: Vec<String> = store
        .list("jasper-sync/devices/0123456789abcdef/v/pk-0123456789abcdef/")
        .unwrap()
        .into_iter()
        .map(|info| info.key)
        .collect();
    assert_eq!(listed, [DEEP]);
}

#[test]
fn a_deep_write_makes_its_own_path_from_the_top_down() {
    let (server, store) = share(Options::default());
    store.put(INDEX, b"{}").unwrap();
    store.put(DEEP, b"object").unwrap();
    assert_eq!(store.get(DEEP).unwrap().unwrap().bytes, b"object");
    let made: Vec<String> = server
        .requests()
        .into_iter()
        .filter(|request| request.starts_with("MKCOL"))
        .collect();
    assert_eq!(
        made,
        [
            "MKCOL /dav/jasper-sync/",
            "MKCOL /dav/jasper-sync/devices/",
            "MKCOL /dav/jasper-sync/devices/0123456789abcdef/",
            "MKCOL /dav/jasper-sync/devices/0123456789abcdef/v/",
            "MKCOL /dav/jasper-sync/devices/0123456789abcdef/v/pk-0123456789abcdef/",
        ]
        .map(str::to_owned)
        .to_vec()
    );

    // Each folder costs one request the first time, and none after that.
    let before = server.requests().len();
    store
        .put(
            "jasper-sync/devices/0123456789abcdef/v/pk-fedcba9876543210/01ARZ3NDEKTSV4RRFFQ69G5FAV",
            b"second",
        )
        .unwrap();
    let after: Vec<String> = server.requests()[before..].to_vec();
    assert_eq!(
        after,
        [
            "MKCOL /dav/jasper-sync/devices/0123456789abcdef/v/pk-fedcba9876543210/".to_owned(),
            "PUT /dav/jasper-sync/devices/0123456789abcdef/v/pk-fedcba9876543210/01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned(),
        ]
    );

    // A server that will not make folders is an error, not a silent loss.
    let (_server, store) = share(Options {
        refuse_mkcol: true,
        ..Options::default()
    });
    let error = store.put(DEEP, b"object").unwrap_err();
    assert!(
        matches!(error, StoreError::Io(ref message) if message.contains("folder")),
        "{error:?}"
    );
}

#[test]
fn wrong_credentials_are_reported_and_right_ones_work() {
    let server = DavServer::start(Options {
        auth: Some(("me".into(), "s3cret".into())),
        ..Options::default()
    });
    let wrong = WebDavStore::open(&format!("{}/", server.url), "me", "nope").unwrap();
    let nameless = WebDavStore::open(&format!("{}/", server.url), "", "").unwrap();
    for store in [&wrong, &nameless] {
        assert_eq!(store.probe().unwrap_err(), StoreError::Unauthorized);
        assert_eq!(store.get(INDEX).unwrap_err(), StoreError::Unauthorized);
        assert!(matches!(
            store.put(INDEX, b"{}"),
            Err(StoreError::Unauthorized)
        ));
        assert_eq!(store.list("").unwrap_err(), StoreError::Unauthorized);
        assert_eq!(store.delete(INDEX).unwrap_err(), StoreError::Unauthorized);
    }
    let right = WebDavStore::open(&format!("{}/", server.url), "me", "s3cret").unwrap();
    right.probe().unwrap();
    let written = right.put(INDEX, b"{}");
    assert!(written.is_ok(), "{written:?} after {:?}", server.requests());
    assert_eq!(server.text(INDEX).as_deref(), Some("{}"));
}

#[test]
fn credentials_are_encoded_the_standard_way() {
    use base64::Engine;
    for (user, password) in [
        ("me", "s3cret"),
        ("", "p"),
        ("a", ""),
        ("\u{e9}\u{4e2d}", "long password with spaces and : colons"),
    ] {
        let expected =
            base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        assert_eq!(basic(user, password), expected);
    }
}

#[test]
fn only_https_or_this_machine_is_spoken() {
    for url in [
        "http://cloud.example.com/dav",
        "http://192.168.1.4:5005/dav",
        "ftp://127.0.0.1/dav",
        "file:///tmp/dav",
        "https://cloud.example.com/dav?token=1",
        "https://cloud.example.com/dav#frag",
        "not a url",
    ] {
        assert!(WebDavStore::open(url, "", "").is_err(), "{url}");
    }
    let remote = WebDavStore::open("https://cloud.example.com/dav/", "", "").unwrap();
    assert_eq!(remote.base, "https://cloud.example.com/dav/");
    assert_eq!(remote.root, "/dav/");
    let local = WebDavStore::open("http://localhost:5005/dav", "", "").unwrap();
    assert_eq!(local.base, "http://localhost:5005/dav/");
}

#[test]
fn a_redirect_is_never_followed() {
    let (server, store) = share(Options {
        redirect: true,
        ..Options::default()
    });
    for attempt in [
        store.probe(),
        store.get(INDEX).map(|_| ()),
        store.put(INDEX, b"{}"),
        store.delete(INDEX),
        store.list("").map(|_| ()),
    ] {
        let error = attempt.unwrap_err();
        assert!(
            matches!(error, StoreError::Io(ref message) if message.contains("redirect")),
            "{error:?}"
        );
    }
    assert_eq!(
        server.requests().len(),
        5,
        "one request each, and nothing after the answer"
    );
}

#[test]
fn keys_are_validated_before_any_request() {
    let (server, store) = share(Options::default());
    for bad in ["", ".hidden", "a/../b", "/abs", "a/", "a\\b"] {
        assert!(
            matches!(store.put(bad, b"x"), Err(StoreError::InvalidKey(_))),
            "{bad:?}"
        );
        assert!(store.get(bad).is_err(), "{bad:?}");
    }
    assert!(matches!(store.list("a"), Err(StoreError::InvalidKey(_))));
    assert!(server.requests().is_empty());
}

#[test]
fn oversized_objects_are_refused_while_reading() {
    let (server, mut store) = share(Options::default());
    store.max_bytes = 8;
    server.seed("notes/big.bin", &[7u8; 9]);
    assert_eq!(
        store.get("notes/big.bin").unwrap_err(),
        StoreError::TooLarge
    );
    assert_eq!(
        store.put("notes/mine.bin", &[7u8; 9]).unwrap_err(),
        StoreError::TooLarge
    );
    assert!(!server.keys().contains(&"notes/mine.bin".to_owned()));
    // A head only ever takes what it asks for.
    assert_eq!(
        store.get_head("notes/big.bin", 4).unwrap().unwrap(),
        [7u8; 4]
    );
}

#[test]
fn a_server_that_ignores_ranges_still_gives_a_head() {
    let (server, store) = share(Options::default());
    let bytes: Vec<u8> = (0..200_000u32).map(|n| n as u8).collect();
    server.seed("notes/big.bin", &bytes);
    assert_eq!(
        store.get_head("notes/big.bin", 16).unwrap().unwrap(),
        bytes[..16]
    );
    server.options().ignore_range = true;
    assert_eq!(
        store.get_head("notes/big.bin", 16).unwrap().unwrap(),
        bytes[..16]
    );
    assert_eq!(store.get("notes/big.bin").unwrap().unwrap().bytes, bytes);
}

#[test]
fn a_failing_write_is_an_error_to_retry() {
    let (_server, store) = share(Options {
        fail_puts: 1,
        ..Options::default()
    });
    let error = store.put(INDEX, b"{}").unwrap_err();
    assert!(error.is_transient(), "{error:?}");
    store.put(INDEX, b"{}").unwrap();
    assert_eq!(store.get(INDEX).unwrap().unwrap().bytes, b"{}");
}

#[test]
fn an_unreachable_share_is_a_transient_error_and_a_missing_one_is_named() {
    let server = DavServer::start(Options::default());
    let url = server.url.clone();
    drop(server);
    let address = url.trim_start_matches("http://").trim_end_matches("/dav");
    while TcpStream::connect(address).is_ok() {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let gone = WebDavStore::open(&format!("{url}/"), "", "").unwrap();
    assert!(gone.get(INDEX).unwrap_err().is_transient());
    assert!(gone.put(INDEX, b"{}").unwrap_err().is_transient());

    // The share itself is not there, as with a mistyped folder.
    let (server, _store) = share(Options::default());
    let wrong = WebDavStore::open(&format!("{}/missing-folder", server.url), "", "").unwrap();
    assert_eq!(wrong.probe().unwrap_err(), StoreError::NotFound);
    assert!(
        wrong.list("").unwrap().is_empty(),
        "reading is safe; only writing would fail"
    );
}

#[test]
fn listings_follow_whichever_path_the_server_reports() {
    let (server, store) = share(Options {
        reported_root: Some("https://inside.example.com/internal/remote.php/dav/files/me".into()),
        omit_etag: true,
        ..Options::default()
    });
    store.put(INDEX, b"{}").unwrap();
    store.put("notes/caf\u{e9}.md", b"x").unwrap();
    assert!(store.list("").unwrap().is_empty());
    assert_eq!(
        store.list("jasper-sync/devices/").unwrap(),
        [ObjectInfo {
            key: INDEX.into(),
            size: 2,
            etag: None,
        }]
    );
    assert_eq!(store.list("notes/").unwrap()[0].key, "notes/caf\u{e9}.md");
    assert_eq!(server.requests().last().unwrap(), "PROPFIND /dav/notes/");
}

#[test]
fn the_sync_engine_runs_over_a_webdav_share() {
    let (server, store) = share(Options::default());
    let (mut a, mut b) = (Device::new("Laptop"), Device::new("Phone"));
    round_trip(&mut a, &store, &mut b, &store);
    assert!(
        server
            .keys()
            .iter()
            .all(|key| key.starts_with("jasper-sync/")),
        "nothing of the vault is written outside the engine's own folder"
    );
}

/// A real server, given by `JASPER_DAV_URL`, `JASPER_DAV_USER` and
/// `JASPER_DAV_PASS`; `rclone serve webdav` on a scratch folder does.
#[test]
#[ignore]
fn a_live_share_round_trips() {
    let Ok(url) = std::env::var("JASPER_DAV_URL") else {
        return;
    };
    let store = WebDavStore::open(
        &url,
        &std::env::var("JASPER_DAV_USER").unwrap_or_default(),
        &std::env::var("JASPER_DAV_PASS").unwrap_or_default(),
    )
    .unwrap();
    store.probe().unwrap();
    let (mut a, mut b) = (Device::new("Laptop"), Device::new("Phone"));
    round_trip(&mut a, &store, &mut b, &store);
    let view = super::super::harness::snapshot(&store);
    println!(
        "{} devices, {} paths",
        view.devices.len(),
        view.entries.len()
    );
}
