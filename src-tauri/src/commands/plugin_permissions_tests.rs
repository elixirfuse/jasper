use super::*;
use std::net::IpAddr;

fn refusal(key: &str, local: Option<&str>, first_hop: bool) -> Refusal {
    Refusal {
        target: Target::parse(key).unwrap(),
        verdict: Verdict::Ask,
        local: local.map(|ip| ip.parse::<IpAddr>().unwrap()),
        first_hop,
    }
}

#[test]
fn only_the_labelled_buttons_grant() {
    let custom = |label: &str| MessageDialogResult::Custom(label.to_owned());
    assert_eq!(answer_of(&custom(ALWAYS)), Answer::Always);
    assert_eq!(answer_of(&custom(FOR_NOW)), Answer::ForNow);
    for no in [
        custom(NO),
        custom(""),
        MessageDialogResult::Cancel,
        MessageDialogResult::No,
        MessageDialogResult::Ok,
        MessageDialogResult::Yes,
    ] {
        assert_eq!(answer_of(&no), Answer::No, "{no:?}");
    }
}

#[test]
fn a_claimed_id_counts_only_if_trusted_in_this_vault() {
    let mut cfg = GlobalConfig::default();
    cfg.approved_plugins
        .entry("v1".into())
        .or_default()
        .insert("git".into());
    assert_eq!(known_plugin(&cfg, "v1", Some("git")), "git");
    assert_eq!(known_plugin(&cfg, "v2", Some("git")), "");
    assert_eq!(known_plugin(&cfg, "v1", Some("Jasper itself")), "");
    assert_eq!(known_plugin(&cfg, "v1", None), "");
}

#[test]
fn a_request_that_changes_something_is_not_sent_twice() {
    let later = refusal("localhost:1", Some("127.0.0.1"), false);
    assert!(may_retry(&later, None));
    assert!(may_retry(&later, Some(" get ")));
    assert!(!may_retry(&later, Some("POST")));
    let first = refusal("localhost:1", Some("127.0.0.1"), true);
    assert!(may_retry(&first, Some("POST")));
}

#[test]
fn the_question_names_the_address_really_contacted() {
    let local = connect_message("git", &refusal("nas.example:8080", Some("10.0.0.8"), true));
    assert!(local.contains("Address: nas.example:8080 (10.0.0.8)"));
    assert!(local.contains("local network"));
    assert!(local.contains("Plugin: git\n"));
    let public = connect_message("", &refusal("example.com", None, true));
    assert!(public.contains("Plugin: unknown\n"));
    assert!(!public.contains("local network"));
}

/// A config written before this field existed must still load, and the
/// permissions must come back as saved.
#[test]
fn permissions_round_trip_and_default_to_none() {
    let old: GlobalConfig = serde_json::from_str("{}").unwrap();
    assert!(old.plugin_permissions.is_empty());
    let mut cfg = GlobalConfig::default();
    let saved = cfg.plugin_permissions.entry("v".into()).or_default();
    saved.blocked_hosts.insert("a.example".into());
    saved.ask_new_hosts = true;
    let text = serde_json::to_string(&cfg).unwrap();
    let back: GlobalConfig = serde_json::from_str(&text).unwrap();
    assert_eq!(back.plugin_permissions, cfg.plugin_permissions);
}

/// The settings the page sends must not be able to carry permissions.
#[test]
fn settings_from_the_page_cannot_grant() {
    let mut cfg = GlobalConfig::default();
    let mut incoming = GlobalConfig::default();
    incoming
        .plugin_permissions
        .entry("v".into())
        .or_default()
        .connect
        .entry("p".into())
        .or_default()
        .insert("localhost:1".into());
    crate::commands::config::merge_webview_settings(&mut cfg, incoming);
    assert!(cfg.plugin_permissions.is_empty());
}
