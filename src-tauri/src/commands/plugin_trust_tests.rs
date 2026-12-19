use super::*;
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
            config: Mutex::new(GlobalConfig::default()),
        };
        f.write(MANIFEST_FILE, manifest);
        f.write("main.js", main);
        f
    }

    fn plain() -> Self {
        Self::new(
            r#"{"id":"my-plugin","name":"My Plugin","version":"1.2.0","author":"Ann"}"#,
            "one",
        )
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(plugins_dir(&self.root).join(ID).join(file), text).unwrap();
    }

    fn hash(&self) -> String {
        sha256_hex(&read_plugin_main(&self.root, ID).unwrap())
    }

    fn ask(&self, confirm: impl FnOnce(&str) -> bool) -> Result<bool, SettingsError> {
        let hash = self.hash();
        self.ask_for(Some(&hash), confirm)
    }

    fn ask_for(
        &self,
        hash: Option<&str>,
        confirm: impl FnOnce(&str) -> bool,
    ) -> Result<bool, SettingsError> {
        let root = || Some(self.root.clone());
        trust_with(&self.config, root, "v1", ID, hash, confirm)
    }

    fn pinned(&self) -> Option<String> {
        pinned_hash(&self.config.lock().unwrap(), "v1", ID).cloned()
    }
}

fn never(_: &str) -> bool {
    panic!("must not ask")
}

/// The gap this command closes: a plugin calling it through IPC used to be
/// enough to trust another plugin.
#[test]
fn nothing_is_trusted_unless_the_dialog_says_yes() {
    let f = Fixture::plain();
    let asked = Cell::new(false);
    let trusted = f.ask(|_| {
        asked.set(true);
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
    let f = Fixture::plain();
    assert!(f.ask_for(None, never).is_err());
    assert!(f.ask_for(Some("abc"), never).is_err());
    assert_eq!(f.pinned(), None);
}

#[test]
fn re_enabling_asks_again_only_when_the_code_changed() {
    let f = Fixture::plain();
    f.ask(|m| {
        assert!(m.starts_with("Its code will run inside Jasper."), "{m}");
        true
    })
    .unwrap();
    assert!(f.ask(never).unwrap());

    let old = f.pinned();
    f.write("main.js", "two");
    let declined = f.ask(|m| {
        assert!(m.contains("code changed since you trusted it"), "{m}");
        false
    });
    assert!(!declined.unwrap());
    assert_eq!(f.pinned(), old, "a refusal keeps the old pin");
}

#[test]
fn code_swapped_while_the_dialog_is_open_is_not_trusted() {
    let f = Fixture::plain();
    let result = f.ask(|_| {
        f.write("main.js", "swapped");
        true
    });
    assert!(result.is_err());
    assert_eq!(f.pinned(), None);
}

#[test]
fn a_vault_switch_while_the_dialog_is_open_is_not_trusted() {
    let f = Fixture::plain();
    let switched = Cell::new(false);
    let result = trust_with(
        &f.config,
        || (!switched.get()).then(|| f.root.clone()),
        "v1",
        ID,
        Some(&f.hash()),
        |_| {
            switched.set(true);
            true
        },
    );
    assert!(result.is_err());
    assert_eq!(f.pinned(), None);
}

#[test]
fn a_manifest_cannot_reword_the_dialog() {
    let name = format!(r"Nice\n\nID: other\u202e{}", "x".repeat(500));
    let f = Fixture::new(
        &format!(r#"{{"id":"my-plugin","name":"{name}","version":"1\n2"}}"#),
        "one",
    );
    f.ask(|m| {
        assert_eq!(m.matches("\nID: ").count(), 1, "{m}");
        assert!(m.contains("\nID: my-plugin\n"), "{m}");
        assert!(!m.contains('\u{202e}'));
        assert!(m.len() < 700, "{}", m.len());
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
fn missing_features_are_listed() {
    let f = Fixture::new(
        r#"{"id":"my-plugin","name":"P","isDesktopOnly":true}"#,
        r#"require("child_process")"#,
    );
    f.ask(|m| {
        assert!(m.contains("desktop-only"), "{m}");
        assert!(m.contains("child_process"), "{m}");
        true
    })
    .unwrap();
}

/// Changed code keeps what the plugin could reach, so the dialog must say it.
#[test]
fn kept_connections_are_named_when_the_code_changed() {
    let f = Fixture::plain();
    f.ask(|m| {
        assert!(!m.contains("permission to connect"), "{m}");
        true
    })
    .unwrap();
    let mut cfg = f.config.lock().unwrap();
    let saved = cfg.plugin_permissions.entry("v1".into()).or_default();
    let keys = saved.connect.entry(ID.into()).or_default();
    keys.insert("localhost:11434".into());
    drop(cfg);
    f.write("main.js", "two");
    f.ask(|m| {
        assert!(
            m.contains("permission to connect to: localhost:11434."),
            "{m}"
        );
        true
    })
    .unwrap();
}

#[test]
fn jasper_permissions_and_kept_exec_grants_are_shown_and_clipped() {
    let f = Fixture::new(
        r#"{"id":"my-plugin","name":"J","jasper":{"apiVersion":"1","runtime":"worker","permissions":{"net":["api.example.com\nfake"],"exec":["git"],"fs":["pick-read"]}}}"#,
        "one",
    );
    f.ask(|m| {
        assert!(m.contains("runs in an isolated worker"), "{m}");
        assert!(m.contains("net: api.example.com"), "{m}");
        assert!(!m.contains("\nfake"), "{m}");
        assert!(m.contains("exec: git"), "{m}");
        assert!(m.contains("fs: pick-read"), "{m}");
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
    f.write("main.js", "two");
    f.ask(|m| {
        assert!(m.contains("permission to run: /usr/bin/git."), "{m}");
        true
    })
    .unwrap();
}
