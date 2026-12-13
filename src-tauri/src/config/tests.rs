use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn vault_id_is_16_lowercase_hex() {
    let id = new_vault_id();
    assert_eq!(id.len(), 16, "id must be 16 chars: {id}");
    assert!(
        id.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "id must be lowercase hex: {id}"
    );
}

#[test]
fn vault_ids_are_unique_under_burst() {
    let mut seen = std::collections::HashSet::new();
    for _ in 0..4096 {
        let id = new_vault_id();
        assert!(seen.insert(id), "duplicate vault id generated");
    }
}

#[test]
fn global_config_default_round_trips() {
    let cfg = GlobalConfig::default();
    let json = serde_json::to_string(&cfg).expect("serialize");
    let back: GlobalConfig = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(cfg, back);
}

#[test]
fn global_config_empty_json_yields_defaults() {
    let cfg: GlobalConfig = serde_json::from_str("{}").expect("deserialize {}");
    assert!(cfg.vaults.is_empty());
    assert_eq!(cfg.vault_path, "");
    assert_eq!(cfg.frame, FrameStyle::Native);
    assert!(!cfg.insider && !cfg.update_disabled && !cfg.disable_gpu && !cfg.cli);
}

#[test]
fn global_config_partial_json_fills_defaults() {
    // Only `insider` and one vault provided; everything else must default.
    let raw = r##"{"insider":true,"vaults":{"abc":{"path":"/x","open":true}}}"##;
    let cfg: GlobalConfig = serde_json::from_str(raw).expect("deserialize partial");
    assert!(cfg.insider);
    let entry = cfg.vaults.get("abc").expect("vault present");
    assert_eq!(entry.path, "/x");
    assert!(entry.open);
    assert_eq!(entry.ts, 0, "missing ts defaults to 0");
}

#[test]
fn global_config_strips_legacy_appearance_keys() {
    // Pre-this-card global configs carried accent_color/font_size; after the
    // move to per-vault config those keys must be ignored on load (serde
    // deny_unknown_fields is OFF, so they're silently dropped — verify the
    // round-trip no longer emits them).
    let raw = r##"{"accent_color":"#ff0000","font_size":20,"insider":true}"##;
    let cfg: GlobalConfig = serde_json::from_str(raw).expect("deserialize legacy");
    assert!(cfg.insider);
    let json = serde_json::to_string(&cfg).unwrap();
    assert!(
        !json.contains("accent_color"),
        "no appearance in global: {json}"
    );
    assert!(
        !json.contains("font_size"),
        "no appearance in global: {json}"
    );
}

#[test]
fn window_state_round_trip_via_files() {
    // Use a temp dir to mimic the app config dir without needing an AppHandle.
    let dir = std::env::temp_dir().join(format!(
        "jasper_ws_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = window_state_path(&dir, "deadbeefdeadbeef");
    let ws = WindowState {
        width: 1200.0,
        height: 800.0,
        x: 10.0,
        y: 20.0,
        maximized: true,
    };
    let json = serde_json::to_string_pretty(&ws).unwrap();
    atomic_write_json(&path, &json).unwrap();

    let raw = std::fs::read_to_string(&path).unwrap();
    let loaded: WindowState = serde_json::from_str(&raw).unwrap();
    assert_eq!(loaded, ws);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn frame_style_serializes_lowercase() {
    assert_eq!(
        serde_json::to_string(&FrameStyle::Native).unwrap(),
        "\"native\""
    );
    assert_eq!(
        serde_json::to_string(&FrameStyle::Custom).unwrap(),
        "\"custom\""
    );
    let f: FrameStyle = serde_json::from_str("\"custom\"").unwrap();
    assert_eq!(f, FrameStyle::Custom);
}

#[cfg(feature = "sync")]
#[test]
fn sync_account_defaults_to_none_and_round_trips_when_set() {
    let cfg: GlobalConfig = serde_json::from_str("{}").expect("deserialize {}");
    assert!(cfg.sync_account.is_none(), "signed-out by default");

    let mut with_session = cfg.clone();
    with_session.sync_account = Some(crate::sync::rest::AccountSession {
        token: "tok123".into(),
        email: "a@b.com".into(),
        name: "A".into(),
    });
    let json = serde_json::to_string(&with_session).unwrap();
    let back: GlobalConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(back.sync_account, with_session.sync_account);
}

#[test]
fn back_compat_settings_alias_is_global_config() {
    // The historical `Settings` name must still construct/serialize as the
    // global config shape (registry + global flags; appearance is per-vault).
    let s: Settings = GlobalConfig::default();
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains("vaults"));
    assert!(json.contains("insider"));
    // Appearance now lives per-vault — assert it's absent from the global file.
    assert!(!json.contains("accent_color"));
}

#[test]
fn global_config_default_matches_empty_json() {
    // Fresh install goes through Default; it must not yield "" for fields
    // whose serde default is field-specific (theme/css_theme/locale).
    let from_empty: GlobalConfig = serde_json::from_str("{}").expect("deserialize {}");
    let def = GlobalConfig::default();
    assert_eq!(def, from_empty);
    assert_eq!(def.theme, "system");
    assert_eq!(def.css_theme, "jasper");
    assert_eq!(def.locale, "auto");
}

/// Config is saved from several threads. Each one changes it under the
/// config lock, releases, then persists. Whatever order the writes land in,
/// the file must end up equal to memory: an older snapshot written after a
/// newer one would undo a change on disk (a revoked plugin trust returning
/// after a restart).
#[test]
fn concurrent_persists_leave_the_newest_config_on_disk() {
    use std::sync::{Arc, Barrier, Mutex};
    const THREADS: usize = 8;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jasper.json");
    let config = Arc::new(Mutex::new(GlobalConfig::default()));
    for round in 0..40 {
        let start = Arc::new(Barrier::new(THREADS));
        let handles: Vec<_> = (0..THREADS)
            .map(|t| {
                let (config, path, start) = (config.clone(), path.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    config
                        .lock()
                        .unwrap()
                        .open_schemes
                        .insert(format!("scheme-{round}-{t}"));
                    persist_to(&path, &config).unwrap();
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let raw = std::fs::read_to_string(&path).unwrap();
        let on_disk: GlobalConfig = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            on_disk.open_schemes,
            config.lock().unwrap().open_schemes,
            "round {round}: an older snapshot was written last"
        );
    }
}

/// Two writers to one destination must both succeed. The temp name used to
/// come from the clock alone, and macOS reports microseconds: writers in the
/// same tick shared a name and the loser failed with "File exists".
#[test]
fn concurrent_atomic_writes_to_one_file_all_succeed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.json");
    let start = std::sync::Arc::new(std::sync::Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (path, start) = (path.clone(), start.clone());
            std::thread::spawn(move || {
                start.wait();
                (0..200).all(|_| atomic_write_json(&path, "{}").is_ok())
            })
        })
        .collect();
    for h in handles {
        assert!(h.join().unwrap(), "a concurrent write failed");
    }
}
