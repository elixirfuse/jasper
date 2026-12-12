//! Read-only, user-initiated import of an Obsidian vault's `.obsidian/` config.
//!
//! Key names/enums below were confirmed against the shipped Obsidian 1.15.1
//! bundle (`obsidian.asar/app.js`); see `docs/VAULT.md`. Design rules:
//!
//! - **Never auto-run.** Detection is passive; import only happens on an
//!   explicit command. `.obsidian/` is only ever READ — never written.
//! - **Data, not code.** Community plugins, themes and CSS snippets are NOT
//!   imported or enabled (they are code/CSS from a possibly-synced folder);
//!   they are reported in `skipped` so the user can install them deliberately
//!   through the normal trust flow.
//! - **Untrusted input.** Every file is size-capped and read through
//!   `resolve_in_vault` (symlink containment); mapped values are re-validated
//!   by `vault_config::validate_config` before use.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::config::MAX_VAULT_JSON_SIZE;
use crate::hotkeys::HotkeyMap;
use crate::security::resolve_in_vault;

/// Obsidian's default config directory name.
pub const OBSIDIAN_DIR: &str = ".obsidian";

/// Result of translating `.obsidian/` into Jasper's per-vault shapes.
#[derive(Debug, Default, Serialize, PartialEq)]
pub struct ImportReport {
    /// Jasper-keyed (snake_case) `app.json`/`appearance.json` overrides.
    pub config: Map<String, Value>,
    /// Hotkeys translated to Jasper chord strings (only commands Jasper has).
    pub hotkeys: HotkeyMap,
    /// Jasper core-plugin id -> enabled.
    pub core_plugins: BTreeMap<String, bool>,
    /// `types.json` property->widget map (identical schema).
    pub types: Map<String, Value>,
    /// Human-readable list of things deliberately NOT imported.
    pub skipped: Vec<String>,
}

/// True if `<root>/.obsidian` exists as a directory (symlink-contained).
pub fn detect(root: &Path) -> bool {
    resolve_in_vault(root, OBSIDIAN_DIR)
        .map(|p| p.is_dir())
        .unwrap_or(false)
}

fn read_json(root: &Path, name: &str) -> Option<Value> {
    let abs = resolve_in_vault(root, &format!("{OBSIDIAN_DIR}/{name}")).ok()?;
    let meta = std::fs::metadata(&abs).ok()?;
    if !meta.is_file() || meta.len() > MAX_VAULT_JSON_SIZE {
        return None;
    }
    serde_json::from_str(&std::fs::read_to_string(abs).ok()?).ok()
}

fn dir_has_entries(root: &Path, name: &str) -> bool {
    resolve_in_vault(root, &format!("{OBSIDIAN_DIR}/{name}"))
        .ok()
        .and_then(|p| std::fs::read_dir(p).ok())
        .is_some_and(|mut d| d.next().is_some())
}

/// Obsidian core-plugin id -> Jasper core-plugin id (`None` = no equivalent).
fn map_core_plugin(id: &str) -> Option<&'static str> {
    Some(match id {
        "file-explorer" => "files",
        "global-search" => "search",
        "switcher" => "quick-switcher",
        "backlink" => "backlinks",
        "outgoing-link" => "outgoing-links",
        "tag-pane" => "tags-view",
        "footnotes" => "footnotes-view",
        "properties" => "properties-view",
        "slash-command" => "slash-commands",
        "zk-prefixer" => "unique-note-creator",
        "webviewer" => "web-viewer",
        "graph" => "graph",
        "canvas" => "canvas",
        "page-preview" => "page-preview",
        "daily-notes" => "daily-notes",
        "periodic-notes" => "periodic-notes",
        "templates" => "templates",
        "note-composer" => "note-composer",
        "command-palette" => "command-palette",
        "bookmarks" => "bookmarks",
        "random-note" => "random-note",
        "outline" => "outline",
        "word-count" => "word-count",
        "slides" => "slides",
        "audio-recorder" => "audio-recorder",
        "workspaces" => "workspaces",
        "file-recovery" => "file-recovery",
        "publish" => "publish",
        "sync" => "sync",
        "bases" => "bases",
        _ => return None, // e.g. "editor-status"
    })
}

/// Obsidian command id -> Jasper hotkey command id (only IDs verified present
/// in Obsidian 1.15.1 AND defined by Jasper's `default_hotkeys`).
fn map_command(id: &str) -> Option<&'static str> {
    Some(match id {
        "switcher:open" => "open-quick-switcher",
        "command-palette:open" => "open-command-palette",
        "global-search:open" => "search-in-vault",
        "markdown:toggle-preview" => "toggle-reading-view",
        "editor:toggle-bold" => "toggle-bold",
        "editor:toggle-italics" => "toggle-italic",
        _ => return None,
    })
}

fn chord(v: &Value) -> Option<String> {
    let key = v.get("key")?.as_str()?;
    if key.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    for m in v.get("modifiers")?.as_array()? {
        parts.push(
            match m.as_str()? {
                "Mod" => "mod",
                "Shift" => "shift",
                "Alt" => "alt",
                "Ctrl" => "ctrl",
                "Meta" => "meta",
                _ => return None,
            }
            .to_owned(),
        );
    }
    parts.push(key.to_lowercase());
    Some(parts.join("+"))
}

/// Translate Obsidian `app.json`+`appearance.json` (already merged, app wins)
/// into Jasper keys. Unknown keys are ignored; values are validated later.
pub fn map_config(src: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    let mut put = |k: &str, v: Value| {
        out.insert(k.to_owned(), v);
    };
    let s = |k: &str| src.get(k).and_then(Value::as_str);
    let b = |k: &str| src.get(k).and_then(Value::as_bool);

    if let Some(v) = s("accentColor").filter(|v| !v.is_empty()) {
        put("accent_color", v.into());
    }
    if let Some(v) = src.get("baseFontSize").and_then(Value::as_u64) {
        put("font_size", v.into());
    }
    if let Some(v) = s("textFontFamily") {
        put("font_family", v.into());
    }
    match s("trashOption") {
        Some("system") => put("delete_mode", "system".into()),
        Some("local") => put("delete_mode", "trash".into()),
        Some("none") => put("delete_mode", "permanent".into()),
        _ => {}
    }
    // attachmentFolderPath: "/" vault root, "./" next to note, "./x" subfolder
    // of the note's folder (lossy -> "current"), anything else a fixed folder.
    if let Some(p) = s("attachmentFolderPath") {
        match p {
            "/" | "" => put("attachment_default_location", "vault".into()),
            "./" | "." => put("attachment_default_location", "current".into()),
            p if p.starts_with("./") => put("attachment_default_location", "current".into()),
            p => {
                put("attachment_default_location", "subfolder".into());
                put("attachment_subfolder_path", p.trim_matches('/').into());
            }
        }
    }
    if let Some(v) = b("useMarkdownLinks") {
        put("use_wikilinks", (!v).into());
    }
    if let Some(v @ ("shortest" | "relative" | "absolute")) = s("newLinkFormat") {
        put("new_link_format", v.into());
    }
    match s("defaultViewMode") {
        Some("source") => put("default_view_mode", "editing".into()),
        Some("preview") => put("default_view_mode", "reading".into()),
        _ => {}
    }
    if let Some(v) = b("livePreview") {
        put(
            "default_edit_mode",
            if v { "live_preview" } else { "source" }.into(),
        );
    }
    if let Some(v @ ("visible" | "hidden" | "source")) = s("propertiesInDocument") {
        put("properties_display", v.into());
    }
    let bool_map = [
        ("alwaysUpdateLinks", "auto_update_links"),
        ("readableLineLength", "readable_line_length"),
        ("strictLineBreaks", "strict_line_breaks"),
        ("showInlineTitle", "show_inline_title"),
        ("foldHeading", "fold_heading"),
        ("foldIndent", "fold_indent"),
        ("showLineNumber", "show_line_numbers"),
        ("showIndentGuide", "show_indentation_guides"),
        ("spellcheck", "spellcheck"),
        ("autoPairBrackets", "auto_pair_brackets"),
        ("smartIndentList", "smart_indent_lists"),
        ("autoConvertHtml", "paste_html_to_markdown"),
        ("focusNewTab", "always_focus_new_tabs"),
        ("promptDelete", "confirm_delete"),
        ("showRibbon", "show_ribbon"),
    ];
    for (from, to) in bool_map {
        if let Some(v) = b(from) {
            put(to, v.into());
        }
    }
    out
}

fn normalize_imported_template(raw: &str) -> String {
    let t = raw.trim().trim_start_matches('/');
    if t.is_empty() {
        return String::new();
    }
    if t.to_ascii_lowercase().ends_with(".md") {
        t.to_owned()
    } else {
        format!("{t}.md")
    }
}

fn import_period_obj(period: &str, obj: &Map<String, Value>, out: &mut Map<String, Value>) {
    if let Some(v) = obj.get("enabled").and_then(Value::as_bool) {
        out.insert(format!("periodic_{period}_enabled"), Value::Bool(v));
    }
    if let Some(v) = obj
        .get("format")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        out.insert(
            format!("periodic_{period}_format"),
            Value::String(v.to_owned()),
        );
    }
    if let Some(v) = obj.get("folder").and_then(Value::as_str) {
        out.insert(
            format!("periodic_{period}_folder"),
            Value::String(v.trim().trim_matches('/').to_owned()),
        );
    }
    if let Some(v) = obj.get("template").and_then(Value::as_str) {
        out.insert(
            format!("periodic_{period}_template"),
            Value::String(normalize_imported_template(v)),
        );
    }
}

/// Import `.obsidian/daily-notes.json` and `.obsidian/plugins/periodic-notes/data.json`
/// (data-only JSON; never executes plugin code).
fn import_periodic_configs(root: &Path, out: &mut Map<String, Value>) {
    if let Some(Value::Object(m)) = read_json(root, "daily-notes.json") {
        import_period_obj("daily", &m, out);
    }
    if let Some(Value::Object(m)) = read_json(root, "plugins/periodic-notes/data.json") {
        for period in ["daily", "weekly", "monthly", "quarterly"] {
            if let Some(Value::Object(p)) = m.get(period) {
                import_period_obj(period, p, out);
            }
        }
    }
}

/// Build an [`ImportReport`] from `<root>/.obsidian/`. Pure read; never writes.
pub fn build_report(root: &Path) -> ImportReport {
    let mut r = ImportReport::default();

    // app.json + appearance.json merged with app winning (Obsidian's order).
    let mut merged = Map::new();
    for name in ["appearance.json", "app.json"] {
        if let Some(Value::Object(m)) = read_json(root, name) {
            merged.extend(m);
        }
    }
    r.config = map_config(&merged);
    // Optional per-plugin JSON configs (`note-composer.json`, `zk-prefixer.json`, `webviewer.json`).
    if let Some(Value::Object(nc)) = read_json(root, "note-composer.json") {
        if let Some(v @ ("link" | "embed" | "none")) =
            nc.get("replacementText").and_then(Value::as_str)
        {
            r.config
                .insert("note_composer_replacement".into(), v.into());
        }
        if let Some(v) = nc.get("template").and_then(Value::as_str) {
            r.config.insert(
                "note_composer_template".into(),
                v.trim_start_matches('/').into(),
            );
        }
        if let Some(v) = nc.get("askBeforeMerging").and_then(Value::as_bool) {
            r.config
                .insert("note_composer_confirm_merge".into(), v.into());
        }
    }
    if let Some(Value::Object(zk)) = read_json(root, "zk-prefixer.json") {
        if let Some(v) = zk.get("folder").and_then(Value::as_str) {
            r.config
                .insert("unique_note_folder".into(), v.trim_matches('/').into());
        }
        if let Some(v) = zk.get("template").and_then(Value::as_str) {
            r.config.insert(
                "unique_note_template".into(),
                v.trim_start_matches('/').into(),
            );
        }
        if let Some(v) = zk
            .get("format")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            r.config
                .insert("unique_note_format".into(), v.trim().into());
        }
    }
    if let Some(Value::Object(wv)) = read_json(root, "webviewer.json") {
        if let Some(v) = wv.get("openExternalURLs").and_then(Value::as_bool) {
            r.config
                .insert("webviewer_open_external_urls".into(), v.into());
        }
        if let Some(v) = wv.get("markdownPath").and_then(Value::as_str) {
            r.config.insert(
                "webviewer_markdown_folder".into(),
                v.trim_matches('/').into(),
            );
        }
    }
    import_periodic_configs(root, &mut r.config);
    crate::vault_config::validate_config(&mut r.config);

    // hotkeys.json
    if let Some(Value::Object(m)) = read_json(root, "hotkeys.json") {
        for (cmd, list) in m {
            let Some(jid) = map_command(&cmd) else {
                r.skipped
                    .push(format!("hotkey for unsupported command `{cmd}`"));
                continue;
            };
            if let Some(arr) = list.as_array() {
                r.hotkeys
                    .insert(jid.to_owned(), arr.iter().filter_map(chord).collect());
            }
        }
    }

    // core-plugins.json: object id->bool, or legacy array of enabled ids.
    match read_json(root, "core-plugins.json") {
        Some(Value::Object(m)) => {
            for (id, v) in m {
                match (map_core_plugin(&id), v.as_bool()) {
                    (Some(j), Some(on)) => {
                        r.core_plugins.insert(j.to_owned(), on);
                    }
                    (None, _) => r
                        .skipped
                        .push(format!("core plugin `{id}` has no Jasper equivalent")),
                    _ => {}
                }
            }
        }
        Some(Value::Array(a)) => {
            for id in a.iter().filter_map(Value::as_str) {
                if let Some(j) = map_core_plugin(id) {
                    r.core_plugins.insert(j.to_owned(), true);
                }
            }
        }
        _ => {}
    }

    // types.json: identical `{ "types": {..} }` envelope.
    if let Some(Value::Object(mut env)) = read_json(root, "types.json") {
        if let Some(Value::Object(t)) = env.remove("types") {
            // Same untrusted-input cleanup as `.jasper/types.json` load.
            r.types = crate::types_config::sanitize(t);
        }
    }

    // Deliberately NOT imported (code / layout):
    if let Some(Value::Array(a)) = read_json(root, "community-plugins.json") {
        if !a.is_empty() {
            r.skipped.push(format!(
                "{} community plugin(s) (code — install and trust them explicitly in Jasper)",
                a.len()
            ));
        }
    }
    if dir_has_entries(root, "themes") {
        r.skipped
            .push("community themes (copy into .jasper/themes to use)".into());
    }
    if dir_has_entries(root, "snippets") {
        r.skipped.push("CSS snippets (not supported)".into());
    }
    if read_json(root, "workspace.json").is_some() {
        r.skipped
            .push("workspace.json layout (incompatible schema)".into());
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn vault() -> (tempfile::TempDir, std::path::PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        fs::create_dir_all(root.join(OBSIDIAN_DIR)).unwrap();
        (d, root)
    }
    fn put(root: &Path, name: &str, body: &str) {
        fs::write(root.join(OBSIDIAN_DIR).join(name), body).unwrap();
    }

    #[test]
    fn detect_requires_dot_obsidian() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        assert!(!detect(&root));
        fs::create_dir(root.join(OBSIDIAN_DIR)).unwrap();
        assert!(detect(&root));
    }

    #[test]
    fn maps_config_keys_and_enums() {
        let (_d, root) = vault();
        put(
            &root,
            "app.json",
            r#"{"useMarkdownLinks":true,"trashOption":"local",
            "defaultViewMode":"preview","livePreview":false,"attachmentFolderPath":"assets/img",
            "newLinkFormat":"relative","showLineNumber":true,"promptDelete":false}"#,
        );
        put(
            &root,
            "appearance.json",
            r##"{"accentColor":"#aabbcc","baseFontSize":18}"##,
        );
        let r = build_report(&root);
        assert_eq!(r.config["use_wikilinks"], false);
        assert_eq!(r.config["delete_mode"], "trash");
        assert_eq!(r.config["default_view_mode"], "reading");
        assert_eq!(r.config["default_edit_mode"], "source");
        assert_eq!(r.config["attachment_default_location"], "subfolder");
        assert_eq!(r.config["attachment_subfolder_path"], "assets/img");
        assert_eq!(r.config["new_link_format"], "relative");
        assert_eq!(r.config["show_line_numbers"], true);
        assert_eq!(r.config["confirm_delete"], false);
        assert_eq!(r.config["accent_color"], "#aabbcc");
        assert_eq!(r.config["font_size"], 18);
    }

    #[test]
    fn hostile_values_are_sanitized() {
        let (_d, root) = vault();
        put(
            &root,
            "appearance.json",
            r#"{"accentColor":"red;background:url(https://evil)","baseFontSize":9999,
               "textFontFamily":"x;}body{background:url(//e)"}"#,
        );
        put(&root, "app.json", r#"{"attachmentFolderPath":"../../etc"}"#);
        let r = build_report(&root);
        assert_ne!(r.config["accent_color"], "red;background:url(https://evil)");
        assert_eq!(r.config["font_size"], 16);
        assert_eq!(r.config["font_family"], "");
        assert_eq!(r.config["attachment_subfolder_path"], "attachments");
    }

    #[test]
    fn translates_hotkeys_and_core_plugins() {
        let (_d, root) = vault();
        put(
            &root,
            "hotkeys.json",
            r#"{"switcher:open":[{"modifiers":["Mod","Shift"],"key":"K"}],
            "editor:toggle-bold":[],"some-plugin:cmd":[{"modifiers":["Mod"],"key":"J"}]}"#,
        );
        put(
            &root,
            "core-plugins.json",
            r#"{"file-explorer":true,"backlink":false,"editor-status":true}"#,
        );
        let r = build_report(&root);
        assert_eq!(
            r.hotkeys["open-quick-switcher"],
            vec!["mod+shift+k".to_string()]
        );
        assert!(r.hotkeys["toggle-bold"].is_empty()); // explicit unbind survives
        assert!(!r.hotkeys.contains_key("some-plugin:cmd"));
        assert!(r.core_plugins["files"]);
        assert!(!r.core_plugins["backlinks"]);
        assert!(r.skipped.iter().any(|s| s.contains("editor-status")));
        assert!(r.skipped.iter().any(|s| s.contains("some-plugin:cmd")));
    }

    #[test]
    fn legacy_core_plugin_array_and_skips_code() {
        let (_d, root) = vault();
        put(&root, "core-plugins.json", r#"["file-explorer","graph"]"#);
        put(
            &root,
            "community-plugins.json",
            r#"["dataview","templater"]"#,
        );
        fs::create_dir_all(root.join(".obsidian/themes/x")).unwrap();
        fs::write(root.join(".obsidian/themes/x/theme.css"), "a{}").unwrap();
        let r = build_report(&root);
        assert!(r.core_plugins["files"]);
        assert!(r.core_plugins["graph"]);
        assert!(r.skipped.iter().any(|s| s.contains("2 community plugin")));
        assert!(r.skipped.iter().any(|s| s.contains("themes")));
    }

    #[test]
    fn oversized_or_corrupt_files_are_ignored() {
        let (_d, root) = vault();
        put(
            &root,
            "app.json",
            &"x".repeat((MAX_VAULT_JSON_SIZE + 1) as usize),
        );
        put(&root, "appearance.json", "not json");
        assert!(build_report(&root).config.is_empty());
    }

    #[test]
    fn imports_core_plugin_json_configs_safely() {
        let (_d, root) = vault();
        put(
            &root,
            "note-composer.json",
            r#"{"replacementText":"embed","template":"Templates/Merge.md","askBeforeMerging":false}"#,
        );
        put(
            &root,
            "zk-prefixer.json",
            r#"{"folder":"Zettels/","template":"Templates/ZK","format":"YYYY-MM-DD-HHmm"}"#,
        );
        put(
            &root,
            "webviewer.json",
            r#"{"openExternalURLs":false,"markdownPath":"Clippings/"}"#,
        );
        let r = build_report(&root);
        assert_eq!(r.config["note_composer_replacement"], "embed");
        assert_eq!(r.config["note_composer_template"], "Templates/Merge.md");
        assert_eq!(r.config["note_composer_confirm_merge"], false);
        assert_eq!(r.config["unique_note_folder"], "Zettels");
        assert_eq!(r.config["unique_note_template"], "Templates/ZK");
        assert_eq!(r.config["unique_note_format"], "YYYY-MM-DD-HHmm");
        assert_eq!(r.config["webviewer_open_external_urls"], false);
        assert_eq!(r.config["webviewer_markdown_folder"], "Clippings");
    }

    #[test]
    fn imports_daily_notes_and_periodic_notes_configs() {
        let (_d, root) = vault();
        put(
            &root,
            "daily-notes.json",
            r#"{"format":"YYYY/MM/YYYY-MM-DD","folder":"Daily","template":"Templates/Daily"}"#,
        );
        fs::create_dir_all(root.join(".obsidian/plugins/periodic-notes")).unwrap();
        put(
            &root,
            "plugins/periodic-notes/data.json",
            r#"{
              "weekly":{"enabled":true,"format":"GGGG-[W]WW","folder":"Weekly","template":"Templates/Weekly.md"},
              "monthly":{"enabled":false,"format":"YYYY-MM","folder":"Monthly"},
              "quarterly":{"enabled":true,"format":"../../bad","folder":"../escape"}
            }"#,
        );
        let r = build_report(&root);
        assert_eq!(r.config["periodic_daily_format"], "YYYY/MM/YYYY-MM-DD");
        assert_eq!(r.config["periodic_daily_folder"], "Daily");
        assert_eq!(r.config["periodic_daily_template"], "Templates/Daily.md");
        assert_eq!(r.config["periodic_weekly_enabled"], true);
        assert_eq!(r.config["periodic_weekly_folder"], "Weekly");
        assert_eq!(r.config["periodic_weekly_template"], "Templates/Weekly.md");
        assert_eq!(r.config["periodic_monthly_enabled"], false);
        assert_eq!(r.config["periodic_monthly_folder"], "Monthly");
        // Hostile quarterly values sanitized to defaults
        assert_eq!(r.config["periodic_quarterly_format"], "YYYY-[Q]Q");
        assert_eq!(r.config["periodic_quarterly_folder"], "");
    }

    #[test]
    fn symlinked_obsidian_dir_outside_vault_is_not_followed() {
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            fs::write(outside.path().join("app.json"), r#"{"baseFontSize":20}"#).unwrap();
            let d = tempfile::tempdir().unwrap();
            let root = d.path().canonicalize().unwrap();
            std::os::unix::fs::symlink(outside.path(), root.join(OBSIDIAN_DIR)).unwrap();
            assert!(!detect(&root));
            assert!(build_report(&root).config.is_empty());
        }
    }
}
