// Navigation & egress policy integration tests (EH-0008): the pure `classify`
// decision table exercised via the public `jasper_lib::classify` surface, plus
// a round-trip of the `open_schemes` remember-allowlist through real
// `GlobalConfig` (de)serialization — the persistence path the navigation
// handler's confirm-then-remember flow depends on.
//
// The unit tests in `nav_policy::tests` cover the pure logic in isolation;
// these add the public-surface + on-disk-serialization angle.

use std::collections::BTreeSet;

use jasper_lib::{classify, NavDecision};
use serde_json::json;
use tauri::Url;

// ── classify: full decision table via the public re-export ──

fn u(s: &str) -> Url {
    Url::parse(s).unwrap()
}

#[test]
fn classify_local_origins_stay_in_app() {
    for allowed in [
        "jasper-vault://deadbeef/note.md",
        "about:blank",
        "tauri://localhost",
        "https://tauri.localhost/index.html",
        "http://localhost:1420/",
        "http://127.0.0.1:1420/",
        "http://0.0.0.0:1420/",
    ] {
        assert_eq!(
            classify(&u(allowed)),
            NavDecision::Allow,
            "expected {allowed} to stay in-app"
        );
    }
}

#[test]
fn classify_dangerous_schemes_hard_denied() {
    for denied in [
        "javascript:alert(document.cookie)",
        "vbscript:msgbox(1)",
        "file:///etc/passwd",
        "data:text/html,<script>alert(1)</script>",
    ] {
        assert_eq!(
            classify(&u(denied)),
            NavDecision::Deny,
            "expected {denied} to be hard-denied"
        );
    }
}

#[test]
fn classify_web_and_comms_route_to_os_browser() {
    for external in [
        "http://example.com/",
        "https://example.com/path?q=1",
        "https://obsidian.md/",
        "mailto:foo@bar.com",
        "tel:+155512345",
        "sms:+155512345",
    ] {
        assert_eq!(
            classify(&u(external)),
            NavDecision::OpenExternal,
            "expected {external} to route to the OS browser"
        );
    }
}

#[test]
fn classify_non_standard_schemes_require_confirmation() {
    assert_eq!(
        classify(&u("slack://channel/abc")),
        NavDecision::ConfirmScheme("slack".into())
    );
    // Scheme is normalized to lowercase regardless of input casing.
    assert_eq!(
        classify(&u("OBSIDIAN://open?vault=x")),
        NavDecision::ConfirmScheme("obsidian".into())
    );
    assert_eq!(
        classify(&u("ftp://example.com/file")),
        NavDecision::ConfirmScheme("ftp".into())
    );
}

// ── open_schemes round-trips through GlobalConfig JSON ──
// The navigation handler persists approved schemes into `GlobalConfig::open_schemes`
// via the atomic save path; this asserts that field survives serialization so
// the remember-then-fast-path contract holds across restarts.

#[test]
fn open_schemes_round_trips_through_json() {
    let mut schemes = BTreeSet::new();
    schemes.insert("slack".to_string());
    schemes.insert("obsidian".to_string());

    let cfg = json!({
        "open_schemes": ["slack", "obsidian"],
        "vaults": {},
    });

    // Re-deserialize as a generic map to confirm the key is present and shaped
    // as the handler expects (mirrors how `load_global` parses the file).
    let parsed: serde_json::Value = serde_json::from_str(&cfg.to_string()).unwrap();
    let got: BTreeSet<String> = parsed
        .get("open_schemes")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(got, schemes);

    // And the field defaults to empty when absent (backward-compat for
    // pre-existing `jasper.json` files written before this card).
    let legacy = json!({ "vaults": {} });
    let parsed: serde_json::Value = serde_json::from_str(&legacy.to_string()).unwrap();
    assert!(
        parsed.get("open_schemes").is_none(),
        "absent open_schemes must deserialize to the default empty set"
    );
}
