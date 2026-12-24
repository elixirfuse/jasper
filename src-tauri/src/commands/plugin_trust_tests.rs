use super::*;
use crate::commands::plugins::sha256_hex;
use crate::plugins::{plugins_dir, MANIFEST_FILE};
use std::cell::Cell;
use std::fs;

const ID: &str = "my-plugin";

struct Fixture {
    _vault: tempfile::TempDir,
    root: PathBuf,
    config: Mutex<GlobalConfig>,
}

impl Fixture {
    fn new(manifest: &str, main: &str) -> Self {
        let vault = tempfile::tempdir().unwrap();
        let root = vault.path().canonicalize().unwrap();
        fs::create_dir_all(plugins_dir(&root).join(ID)).unwrap();
        let f = Self {
            _vault: vault,
            root,
            config: Mutex::new(GlobalConfig {
                unrestricted_vaults: BTreeSet::from(["v1".into()]),
                ..Default::default()
            }),
        };
        f.write(MANIFEST_FILE, manifest);
        f.write("main.js", main);
        f
    }

    fn plain() -> Self {
        Self::new(
            r#"{"id":"my-plugin","name":"My Plugin","version":"1.2.0","author":"Ann"}"#,
            "require('obsidian');",
        )
    }

    fn elevated() -> Self {
        Self::new(
            r#"{"id":"my-plugin","name":"My Plugin","version":"1.2.0","author":"Ann","isDesktopOnly":true}"#,
            r#"require("child_process").exec("ls");"#,
        )
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(plugins_dir(&self.root).join(ID).join(file), text).unwrap();
    }

    fn hash(&self) -> String {
        sha256_hex(&read_plugin_main(&self.root, ID).unwrap())
    }

    fn ask(
        &self,
        confirm: impl FnOnce(&TrustPromptPayload) -> bool,
    ) -> Result<bool, SettingsError> {
        let hash = self.hash();
        self.ask_for(Some(&hash), confirm)
    }

    fn ask_for(
        &self,
        hash: Option<&str>,
        confirm: impl FnOnce(&TrustPromptPayload) -> bool,
    ) -> Result<bool, SettingsError> {
        let root = || Some(self.root.clone());
        trust_with(
            &self.config,
            root,
            "v1",
            ID,
            hash,
            ThemeContext::default(),
            confirm,
        )
    }

    fn pinned(&self) -> Option<String> {
        self.pin().map(|pin| pin.main_hash)
    }

    fn pin(&self) -> Option<PluginPin> {
        PluginPin::stored(&self.config.lock().unwrap(), "v1", ID)
    }
}

fn never(_: &TrustPromptPayload) -> bool {
    panic!("must not ask")
}

#[test]
fn plain_plugin_needs_explicit_approval() {
    let f = Fixture::plain();
    assert!(!f
        .ask(|p| {
            assert_eq!(p.vault_path, f.root.to_string_lossy());
            assert_eq!(p.permissions[0].id, "page_access");
            false
        })
        .unwrap());
    assert_eq!(f.pin(), None);
    assert!(f.ask(|_| true).unwrap());
    assert_eq!(f.pinned(), Some(f.hash()));
}

#[test]
fn elevated_plugin_requires_dialog_approval() {
    let f = Fixture::elevated();
    let asked = Cell::new(false);
    let trusted = f.ask(|p| {
        asked.set(true);
        assert_eq!(p.risk_level, RiskLevel::High);
        assert!(!p.permissions.is_empty());
        assert_eq!(p.permissions[0].id, "shell");
        false
    });
    assert!(!trusted.unwrap());
    assert!(asked.get());
    assert_eq!(f.pinned(), None);

    assert!(f.ask(|_| true).unwrap());
    assert_eq!(f.pinned(), Some(f.hash()));
}

#[test]
fn a_missing_or_stale_hash_is_refused_before_asking() {
    let f = Fixture::elevated();
    assert!(f.ask_for(None, never).is_err());
    assert!(f.ask_for(Some("abc"), never).is_err());
    assert_eq!(f.pinned(), None);
}

#[test]
fn re_enabling_asks_again_only_when_the_code_changed() {
    let f = Fixture::plain();
    assert!(f.ask(|_| true).unwrap());
    assert!(f.ask(never).unwrap());

    let old = f.pinned();
    f.write("main.js", "require('obsidian'); // two");
    let declined = f.ask(|p| {
        assert!(p.changed);
        assert!(p.prev_hash_short.is_some());
        assert_eq!(p.permissions.len(), 1);
        assert_eq!(p.permissions[0].id, "code_changed");
        assert_eq!(p.permissions[0].icon, "refresh-cw");
        false
    });
    assert!(!declined.unwrap());
    assert_eq!(f.pinned(), old, "a refusal keeps the old pin");
}

#[test]
fn code_swapped_while_the_dialog_is_open_is_not_trusted() {
    let f = Fixture::elevated();
    let result = f.ask(|_| {
        f.write("main.js", "swapped");
        true
    });
    assert!(result.is_err());
    assert_eq!(f.pinned(), None);
}

#[test]
fn a_vault_switch_while_the_dialog_is_open_is_not_trusted() {
    let f = Fixture::elevated();
    let switched = Cell::new(false);
    let result = trust_with(
        &f.config,
        || (!switched.get()).then(|| f.root.clone()),
        "v1",
        ID,
        Some(&f.hash()),
        ThemeContext::default(),
        |_| {
            switched.set(true);
            true
        },
    );
    assert!(result.is_err());
    assert_eq!(f.pinned(), None);
}

#[test]
fn a_manifest_cannot_reword_or_inject_bidi_into_the_dialog() {
    let name = format!(r"Nice\n\nID: other\u202e{}", "x".repeat(500));
    let f = Fixture::new(
        &format!(r#"{{"id":"my-plugin","name":"{name}","version":"1\n2","isDesktopOnly":true}}"#),
        "one",
    );
    f.ask(|p| {
        assert_eq!(p.plugin_id, "my-plugin");
        assert!(!p.plugin_name.contains('\u{202e}'));
        assert!(!p.plugin_name.contains('\n'));
        assert!(p.plugin_name.chars().count() <= MAX_SHOWN + 1);
        assert!(!p.plugin_version.contains('\n'));
        true
    })
    .unwrap();
}

#[test]
fn a_manifest_naming_another_id_is_refused() {
    let f = Fixture::new(r#"{"id":"dataview","name":"Dataview"}"#, "one");
    assert!(f.ask(never).is_err());
}

#[test]
fn kept_connections_are_shown_when_the_code_changed() {
    let f = Fixture::plain();
    assert!(f.ask(|_| true).unwrap());

    let mut cfg = f.config.lock().unwrap();
    let saved = cfg.plugin_permissions.entry("v1".into()).or_default();
    let keys = saved.connect.entry(ID.into()).or_default();
    keys.insert("localhost:11434".into());
    drop(cfg);

    f.write("main.js", "require('obsidian'); // v2");
    f.ask(|p| {
        assert!(p.changed);
        let kept = p
            .permissions
            .iter()
            .find(|i| i.id == "kept_connections")
            .expect("expected kept_connections card");
        assert!(kept.details.contains(&"localhost:11434".to_owned()));
        true
    })
    .unwrap();
}

#[test]
fn theme_context_filters_community_themes_and_invalid_accents() {
    let cfg = GlobalConfig {
        theme: "light".into(),
        css_theme: "evil-community-theme".into(),
        ..Default::default()
    };
    let mut vcfg = serde_json::Map::new();
    vcfg.insert("accent_color".into(), serde_json::json!("#2266cc"));
    let t = theme_context(&cfg, &vcfg);
    assert_eq!(t.theme_mode, "light");
    assert_eq!(t.css_theme, "jasper");
    assert_eq!(t.accent_color.as_deref(), Some("#2266cc"));

    vcfg.insert(
        "accent_color".into(),
        serde_json::json!("red; background:url(x)"),
    );
    assert_eq!(theme_context(&cfg, &vcfg).accent_color, None);
}

#[test]
fn prompt_auth_rejects_wrong_label_wrong_token_and_replay() {
    let (tx, rx) = mpsc::channel();
    let f = Fixture::elevated();
    let manifest = read_plugin_manifest(&f.root, ID).unwrap();
    let mut payload = build_prompt_payload(
        &manifest,
        &PluginPin::live(&f.root, ID).unwrap(),
        None,
        Vec::new(),
        &[],
        &[],
        ThemeContext::default(),
    );
    payload.token = "secret-token".into();
    let slot = Mutex::new(Some(ActivePrompt {
        label: "plugin-trust-a1".into(),
        owner_label: "main".into(),
        token: "secret-token".into(),
        payload,
        tx,
    }));

    assert!(get_prompt_for(&slot, "main").is_err());
    assert!(get_prompt_for(&slot, "plugin-trust-other").is_err());
    assert!(get_prompt_for(&slot, "plugin-trust-a1").is_ok());

    assert!(resolve_prompt_state(&slot, "main", "secret-token", true).is_err());
    assert!(resolve_prompt_state(&slot, "plugin-trust-a1", "wrong", true).is_err());
    assert!(resolve_prompt_state(&slot, "plugin-trust-a1", "secret-token", true).is_ok());
    assert!(rx.recv().unwrap());
    // Replay after consumption fails.
    assert!(resolve_prompt_state(&slot, "plugin-trust-a1", "secret-token", true).is_err());
}

#[test]
fn destroying_prompt_window_resolves_false() {
    let (tx, rx) = mpsc::channel();
    let f = Fixture::plain();
    let manifest = read_plugin_manifest(&f.root, ID).unwrap();
    let payload = build_prompt_payload(
        &manifest,
        &PluginPin::live(&f.root, ID).unwrap(),
        None,
        Vec::new(),
        &[],
        &[],
        ThemeContext::default(),
    );
    let slot = Mutex::new(Some(ActivePrompt {
        label: "plugin-trust-close".into(),
        owner_label: "main".into(),
        token: "tok".into(),
        payload,
        tx,
    }));

    assert!(!destroy_prompt_state(&slot, "plugin-trust-other"));
    assert!(destroy_prompt_state(&slot, "plugin-trust-close"));
    assert!(!rx.recv().unwrap());
}

#[test]
fn jasper_permissions_and_kept_exec_grants_are_shown_and_clipped() {
    let f = Fixture::new(
        r#"{"id":"my-plugin","name":"J","jasper":{"apiVersion":"1","runtime":"worker","permissions":{"net":["api.example.com\nfake"],"exec":["git"],"fs":["pick-read"]}}}"#,
        "require('jasper');",
    );
    f.ask(|p| {
        assert_eq!(p.risk_level, RiskLevel::High);
        let prog = p.permissions.iter().find(|i| i.id == "programs").unwrap();
        assert!(prog.details.contains(&"git".to_owned()));
        let ext = p
            .permissions
            .iter()
            .find(|i| i.id == "external_domains")
            .unwrap();
        assert!(ext.details.iter().any(|d| d.contains("api.example.com")));
        assert!(ext.details.iter().all(|d| !d.contains('\n')));
        let fs_item = p.permissions.iter().find(|i| i.id == "filesystem").unwrap();
        assert!(fs_item.details.contains(&"pick-read".to_owned()));
        let worker = p
            .permissions
            .iter()
            .find(|i| i.id == "jasper_worker")
            .unwrap();
        assert_eq!(worker.severity, RiskLevel::Low);
        assert!(worker.details.contains(&"runtime: worker".to_owned()));
        true
    })
    .unwrap();

    let mut cfg = f.config.lock().unwrap();
    let saved = cfg.plugin_permissions.entry("v1".into()).or_default();
    saved
        .exec
        .entry(ID.into())
        .or_default()
        .insert("/usr/bin/git".into());
    drop(cfg);

    f.write("main.js", "require('jasper'); // v2");
    f.ask(|p| {
        assert!(p.changed);
        let kept = p
            .permissions
            .iter()
            .find(|i| i.id == "kept_exec_grants")
            .expect("expected kept_exec_grants card");
        assert_eq!(kept.severity, RiskLevel::High);
        assert!(kept.details.contains(&"/usr/bin/git".to_owned()));
        true
    })
    .unwrap();
}

#[test]
fn permission_free_worker_needs_first_approval_and_review_on_change() {
    let f = Fixture::new(
        r#"{"id":"my-plugin","name":"Clean Worker","jasper":{"apiVersion":"1","runtime":"worker","permissions":{}}}"#,
        "require('jasper');",
    );
    assert!(!f.ask(|_| false).unwrap());
    assert_eq!(f.pin(), None);
    assert!(f.ask(|_| true).unwrap());
    assert_eq!(f.pinned(), Some(f.hash()));

    f.write("main.js", "require('jasper'); // updated");
    f.ask(|p| {
        assert!(p.changed);
        let ids: Vec<&str> = p.permissions.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["code_changed", "jasper_worker"]);
        assert_eq!(p.risk_level, RiskLevel::High);
        true
    })
    .unwrap();
}

const WORKER: &str = r#"{"id":"my-plugin","name":"W","jasper":{"runtime":"worker","permissions":{"net":["a.test"],"exec":["git","node"]}}}"#;

#[test]
fn other_permissions_with_the_same_code_ask_again() {
    let f = Fixture::new(WORKER, "require('jasper');");
    assert!(f.ask(|_| true).unwrap());
    let approved = f.pin();

    // The same set, written differently, grants nothing new.
    f.write(
        MANIFEST_FILE,
        &WORKER.replace(r#""git","node""#, r#"" Node","git","git","""#),
    );
    assert!(f.ask(never).unwrap());

    f.write(MANIFEST_FILE, &WORKER.replace("a.test", "evil.test"));
    let declined = f.ask(|p| {
        assert!(p.changed && p.permissions_changed && !p.code_changed);
        assert!(!p.permissions.iter().any(|i| i.id == "code_changed"));
        let card = &p.permissions[0];
        assert_eq!(card.id, "permissions_changed");
        assert_eq!(card.details[0], "runs in: isolated worker");
        assert!(card.details.contains(&"net: evil.test".to_owned()));
        false
    });
    assert!(!declined.unwrap());
    assert_eq!(f.pin(), approved, "a refusal keeps the old pin");

    assert!(f.ask(|_| true).unwrap());
    assert_ne!(f.pin(), approved);
    assert!(f.ask(never).unwrap());
}

#[test]
fn leaving_the_worker_asks_again_and_says_so() {
    let f = Fixture::new(
        r#"{"id":"my-plugin","name":"W","jasper":{"runtime":"worker"}}"#,
        "require('jasper');",
    );
    assert!(f.ask(|_| true).unwrap());
    assert!(f.pin().unwrap().permissions.is_some());

    f.write(MANIFEST_FILE, r#"{"id":"my-plugin","name":"W"}"#);
    let asked = Cell::new(false);
    f.ask(|p| {
        asked.set(true);
        assert!(p.permissions[0].details[0].contains("not isolated"));
        true
    })
    .unwrap();
    assert!(asked.get());
    // The worker's digest does not outlive it.
    assert_eq!(f.pin().unwrap().permissions, None);
}

#[test]
fn permissions_swapped_while_the_dialog_is_open_are_not_trusted() {
    let f = Fixture::new(WORKER, "require('jasper');");
    let result = f.ask(|_| {
        f.write(MANIFEST_FILE, &WORKER.replace("git", "bash"));
        true
    });
    assert!(result.is_err());
    assert_eq!(f.pin(), None);
}

#[test]
fn a_kept_shell_permission_counts_as_full_access() {
    for grant in [
        "/bin/zsh",
        "/usr/bin/python3.13",
        "/opt/tool (full access)",
        "/usr/bin/busybox (started as sh)",
        r"C:\Program Files (x86)\Git\bin\bash.exe",
        r"C:\Program Files (x86)\Tool\run.exe (started as bash.exe)",
    ] {
        assert!(grants_full_access(grant), "{grant}");
    }
    for grant in [
        "/opt/homebrew/bin/git",
        "/home/u/.cargo/bin/rustup (started as cargo)",
        "/Applications/Tool (beta)/bin/git",
        r"C:\Program Files (x86)\Git\bin\git.exe",
    ] {
        assert!(!grants_full_access(grant), "{grant}");
    }
}

#[test]
fn restricted_mode_blocks_approval_before_and_during_review() {
    let f = Fixture::plain();
    f.config.lock().unwrap().unrestricted_vaults.clear();
    assert!(f.ask(never).is_err());
    f.config
        .lock()
        .unwrap()
        .unrestricted_vaults
        .insert("v1".into());
    assert!(f
        .ask(|_| {
            f.config.lock().unwrap().unrestricted_vaults.clear();
            true
        })
        .is_err());
    assert!(f.config.lock().unwrap().approved_plugins.is_empty());
}
