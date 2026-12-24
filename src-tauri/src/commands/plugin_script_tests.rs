use super::*;
use crate::{config, VaultIdentity};
use std::fs;
use std::path::{Path, PathBuf};

const CODE: &str = "module.exports = class {}; // no newline at the end";

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    state: Session,
}

fn write_plugin(root: &Path, id: &str, code: &str, extra: &str) {
    let dir = root.join(".jasper/plugins").join(id);
    fs::create_dir_all(&dir).unwrap();
    let manifest = format!(r#"{{"id":"{id}","name":"N","version":"1.0"{extra}}}"#);
    fs::write(dir.join("manifest.json"), manifest).unwrap();
    fs::write(dir.join("main.js"), code).unwrap();
}

fn publish(state: &VaultSession, root: &Path, id: &str) {
    state.publish_identity(VaultIdentity {
        root: root.to_path_buf(),
        id: id.into(),
        token: "session".into(),
        case_insensitive: false,
    });
}

/// Vault `v1`, open and unrestricted, with the approved plugin `p`.
fn fixture(extra: &str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    write_plugin(&root, "p", CODE, extra);
    let state = Session(AppState::default().session("main"));
    {
        let mut cfg = state.config.lock().unwrap();
        config::upsert_vault_by_path(&mut cfg, root.to_str().unwrap(), || "v1".into());
        cfg.unrestricted_vaults.insert("v1".into());
        PluginPin::live(&root, "p")
            .unwrap()
            .store(&mut cfg, "v1", "p");
    }
    publish(&state, &root, "v1");
    Fixture {
        _dir: dir,
        root,
        state,
    }
}

fn prepare(f: &Fixture) -> Result<PreparedPlugin, VaultError> {
    tauri::async_runtime::block_on(prepare_trusted_plugin(f.state.clone(), "p".into()))
}

/// The uri as the handler sees it (wry undoes the Windows form first).
fn uri(p: &PreparedPlugin) -> String {
    p.url
        .as_ref()
        .unwrap()
        .replace("http://jasper-plugin.", "jasper-plugin://")
}

#[test]
fn an_approved_plugin_is_served_once_as_the_text_that_was_hashed() {
    let f = fixture("");
    let prepared = prepare(&f).unwrap();
    assert!(prepared.code.is_none());
    // A sync client swaps the file after the check.
    write_plugin(&f.root, "p", "evil()", "");
    let script = redeem(&f.state, &uri(&prepared)).unwrap();
    assert!(script.contains(CODE) && !script.contains("evil"));
    assert!(redeem(&f.state, &uri(&prepared)).is_none(), "used twice");
    assert!(prepare(&f).is_err(), "the changed file is not approved");
}

#[test]
fn a_ticket_dies_with_the_approval_the_mode_and_the_vault() {
    type Change = fn(&Fixture);
    let cases: [(&str, Change); 5] = [
        ("approval revoked", |f| {
            PluginPin::forget(&mut f.state.config.lock().unwrap(), "v1", "p")
        }),
        ("another version approved", |f| {
            let mut pin = PluginPin::live(&f.root, "p").unwrap();
            pin.main_hash = "other".into();
            pin.store(&mut f.state.config.lock().unwrap(), "v1", "p");
        }),
        ("restricted mode", |f| {
            let mut cfg = f.state.config.lock().unwrap();
            cfg.unrestricted_vaults.clear();
        }),
        ("vault closed, then opened again", |f| {
            f.state.clear_identity();
            publish(&f.state, &f.root, "v1");
        }),
        ("another vault in this window", |f| {
            // Not through clear_identity: the id check has to hold by itself.
            let mut cfg = f.state.config.lock().unwrap();
            cfg.vaults.clear();
            config::upsert_vault_by_path(&mut cfg, f.root.to_str().unwrap(), || "v2".into());
            cfg.unrestricted_vaults.insert("v2".into());
            PluginPin::live(&f.root, "p")
                .unwrap()
                .store(&mut cfg, "v2", "p");
            drop(cfg);
            publish(&f.state, &f.root, "v2");
        }),
    ];
    let alive: Vec<_> = cases
        .into_iter()
        .filter(|(_, change)| {
            let f = fixture("");
            let prepared = prepare(&f).unwrap();
            change(&f);
            redeem(&f.state, &uri(&prepared)).is_some()
        })
        .map(|(name, _)| name)
        .collect();
    assert!(alive.is_empty(), "still served after: {alive:?}");
}

#[test]
fn a_ticket_belongs_to_one_window_and_only_the_newest_one_counts() {
    let f = fixture("");
    let first = prepare(&f).unwrap();
    let other = Session(AppState::default().session("other"));
    assert!(redeem(&other, &uri(&first)).is_none());
    let second = prepare(&f).unwrap();
    assert!(redeem(&f.state, &uri(&first)).is_none());
    for wrong in [
        "jasper-plugin://localhost/",
        "jasper-plugin://localhost/p",
        "jasper-vault://localhost/x",
    ] {
        assert!(redeem(&f.state, wrong).is_none(), "{wrong}");
    }
    assert!(redeem(&f.state, &uri(&second)).is_some());
}

#[test]
fn a_worker_plugin_never_gets_a_script_for_the_page() {
    let f = fixture(r#","jasper":{"runtime":"worker"}"#);
    let prepared = prepare(&f).unwrap();
    assert_eq!(prepared.code.as_deref(), Some(CODE));
    assert!(prepared.url.is_none());
    assert!(f.state.plugin_scripts.slots().is_empty());
    // As plugin_loader.js reads it.
    let sent = serde_json::to_value(&prepared).unwrap();
    assert_eq!(sent["manifest"]["jasper"]["runtime"], "worker");
    assert!(sent.get("url").is_none());
}

#[test]
fn the_response_can_only_be_a_script_for_the_app() {
    let ok = respond(Some("x".into()), Some("http://tauri.localhost"));
    let header = |name: &str| ok.headers()[name].to_str().unwrap().to_owned();
    assert_eq!(header("content-type"), "text/javascript; charset=utf-8");
    assert_eq!(header("x-content-type-options"), "nosniff");
    assert_eq!(header("content-security-policy"), "sandbox");
    assert_eq!(header("x-frame-options"), "DENY");
    assert_eq!(header("cache-control"), "no-store");
    assert_eq!(
        header("access-control-allow-origin"),
        "http://tauri.localhost"
    );
    for foreign in ["https://evil.example", "null", "tauri://evil"] {
        assert_ne!(app_origin(Some(foreign)), foreign);
    }
    let refused = respond(None, None);
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert!(refused.body().is_empty());
}

#[test]
fn the_loader_passes_the_parameters_the_wrapper_declares() {
    let js = include_str!("../../../src/js/plugins/plugin_loader.js");
    let list = js
        .split_once("const _PLUGIN_WRAPPER_PARAMS = '")
        .and_then(|(_, rest)| rest.split_once("'.split(',')"))
        .expect("_PLUGIN_WRAPPER_PARAMS not found")
        .0;
    assert_eq!(list, WRAPPER_PARAMS);
}

#[test]
fn both_url_forms_reach_the_handler_and_the_csp_names_them() {
    assert_eq!(
        script_url("t", "p", false),
        "jasper-plugin://localhost/t/p.js"
    );
    assert_eq!(
        script_url("t", "p", true),
        "http://jasper-plugin.localhost/t/p.js"
    );
    let conf: serde_json::Value =
        serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
    let csp = conf["app"]["security"]["csp"].as_str().unwrap();
    for directive in csp.split(';') {
        let mut words = directive.split_whitespace();
        let name = words.next().unwrap();
        let sources: Vec<_> = words.collect();
        for source in ["jasper-plugin:", "http://jasper-plugin.localhost"] {
            assert_eq!(sources.contains(&source), name == "script-src", "{name}");
        }
        if name == "script-src" {
            assert!(!sources.iter().any(|s| s.contains("jasper-vault")));
        }
    }
}

#[test]
fn a_folder_name_stays_one_part_of_the_url() {
    let url = script_url("t", "../a b?#\n", false);
    assert_eq!(url, "jasper-plugin://localhost/t/..%2Fa%20b%3F%23%0A.js");
}
