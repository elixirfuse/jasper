//! Per-vault `.jasper/` split-file config: load+merge, atomic split-save, seed.
//!
//! Faithful to EH-0015 (Obsidian's Vault class). Per-vault config is stored as
//! multiple JSON files under `<vault>/.jasper/`:
//!   - `appearance.json` — visual keys (`accent_color`, `font_size`, …).
//!   - `app.json`        — everything else (editor prefs, `delete_mode`, …).
//!   - `hotkeys.json`    — keyboard shortcuts (read-only here for now).
//!
//! ## Merge order (app wins)
//! `load` reads `appearance.json` and `app.json`, then merges them as
//! `Object.assign({}, appearance, app)` — i.e. `app.json` keys override
//! `appearance.json` on collision (matches Obsidian's `reloadConfig`, card
//! EH-0015 bite 2). Known keys absent from both files are injected with their
//! defaults so callers always get a complete object.
//!
//! ## Split-save
//! `split_save` partitions the merged map by [`APPEARANCE_KEYS`] and writes the
//! two files back. Both writes are atomic (temp-then-rename via
//! [`atomic_write_json`]) — strictly better than Obsidian's direct
//! truncate-and-overwrite, which is non-atomic per the EH-0015 evidence.
//!
//! ## Atomicity note
//! The two files are written sequentially (appearance then app); a crash
//! between them can leave the pair half-flushed. This matches Obsidian's
//! behavior (its `saveConfig` writes the two files sequentially too) and is
//! acceptable: the merged read on next load self-heals from whichever files
//! survived.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::config::{atomic_write_json, SettingsError, VAULT_CONFIG_DIR};

/// Keys routed to `appearance.json` on save (the `AC` set analog, card EH-0015
/// bite 2). `delete_mode` and all future editor/app keys go to `app.json`.
pub const APPEARANCE_KEYS: &[&str] = &[
    "accent_color",
    "font_size",
    "reading_font_preset",
    "font_family",
    "interface_font",
    "monospace_font",
    "reduce_motion",
];

/// Default `accent_color` (CSS hex). Jasper Terracotta.
pub(crate) const DEFAULT_ACCENT: &str = "#c04a27";
/// Default `font_size` (px).
pub(crate) const DEFAULT_FONT_SIZE: u32 = 16;
/// Default `delete_mode` — route to the OS recycle bin.
pub(crate) const DEFAULT_DELETE_MODE: &str = "system";

// ── Attachment storage defaults ──────────────────────────
// These support binary media pasting: the paste/drop flow will read
// `attachment_default_location` to decide where to store a pasted image/file, and
// `attachment_subfolder_path` for subfolder routing. `attachment_file_format`
// carries a `${date}` placeholder the frontend expands. All three live in `app.json`
// (NOT `appearance.json`) because they are storage settings, not visual ones,
// so they stay out of `APPEARANCE_KEYS` and route through `split_save`'s app branch.
/// Default attachment root: `"vault"` (vault root), `"current"` (active note's
/// folder), or `"subfolder"` (a single configurable folder across the vault).
pub(crate) const DEFAULT_ATTACHMENT_LOCATION: &str = "vault";
/// Folder used when `attachment_default_location == "subfolder"`. Vault-relative.
pub(crate) const DEFAULT_ATTACHMENT_SUBFOLDER: &str = "attachments";
/// Filename template for new attachments. `${date}` is expanded by the frontend.
pub(crate) const DEFAULT_ATTACHMENT_FORMAT: &str = "Pasted-${date}.png";
/// Default template folder location (empty = none configured).
pub(crate) const DEFAULT_TEMPLATE_FOLDER: &str = "";
/// Default date format for template {{date}} substitution.
pub(crate) const DEFAULT_DATE_FORMAT: &str = "YYYY-MM-DD";
/// Default time format for template {{time}} substitution.
pub(crate) const DEFAULT_TIME_FORMAT: &str = "HH:mm";

/// Config file stems under `.jasper/`.
const APPEARANCE_STEM: &str = "appearance";
const APP_STEM: &str = "app";

/// `<vault>/.jasper/<name>.json`. `root` must already be canonical.
pub fn vault_config_path(root: &Path, name: &str) -> PathBuf {
    root.join(VAULT_CONFIG_DIR).join(format!("{name}.json"))
}

/// Read a per-vault config JSON file as an object map. Returns an empty map if
/// the file is absent (mirrors Obsidian's `readJson` ENOENT → null → {}).
/// Non-object JSON or a parse error propagates as a [`SettingsError`].
fn read_object(root: &Path, name: &str) -> Result<Map<String, Value>, SettingsError> {
    let path = vault_config_path(root, name);
    if !path.exists() {
        return Ok(Map::new());
    }
    let raw = crate::config::read_capped_json(&path)?;
    let value: Value = serde_json::from_str(&raw)?;
    match value {
        Value::Object(map) => Ok(map),
        // A non-object file (array/string/number) is treated as empty so a
        // corrupt appearance.json can never brick vault open.
        _ => Ok(Map::new()),
    }
}

/// Inject defaults for known keys that are still absent after the merge, so
/// callers always receive a complete object. Mirrors Obsidian's "defaults
/// applied at read sites" pattern but consolidates it here for the merged map.
///
/// `pub` so callers that need a defaulted map without going through `load`
/// (e.g. `open_vault_root`'s error fallback, or `seed_defaults`) can reuse the
/// single source of truth for what the defaults are, instead of hand-rolling
/// a second copy.
pub fn inject_defaults(map: &mut Map<String, Value>) {
    map.entry("accent_color")
        .or_insert_with(|| Value::String(DEFAULT_ACCENT.to_owned()));
    map.entry("font_size")
        .or_insert_with(|| Value::Number(DEFAULT_FONT_SIZE.into()));
    map.entry("delete_mode")
        .or_insert_with(|| Value::String(DEFAULT_DELETE_MODE.to_owned()));
    map.entry("attachment_default_location")
        .or_insert_with(|| Value::String(DEFAULT_ATTACHMENT_LOCATION.to_owned()));
    map.entry("attachment_subfolder_path")
        .or_insert_with(|| Value::String(DEFAULT_ATTACHMENT_SUBFOLDER.to_owned()));
    map.entry("attachment_file_format")
        .or_insert_with(|| Value::String(DEFAULT_ATTACHMENT_FORMAT.to_owned()));
    map.entry("show_ribbon")
        .or_insert_with(|| Value::Bool(true));
    map.entry("font_family")
        .or_insert_with(|| Value::String(String::new()));
    map.entry("reading_font_preset")
        .or_insert_with(|| Value::String("sans".to_owned()));

    // ── Editor settings (app.json) ──
    map.entry("always_focus_new_tabs")
        .or_insert_with(|| Value::Bool(true));
    map.entry("default_view_mode")
        .or_insert_with(|| Value::String("editing".into()));
    map.entry("default_edit_mode")
        .or_insert_with(|| Value::String("live_preview".into()));
    map.entry("show_edit_mode_status")
        .or_insert_with(|| Value::Bool(true));
    map.entry("readable_line_length")
        .or_insert_with(|| Value::Bool(true));
    map.entry("strict_line_breaks")
        .or_insert_with(|| Value::Bool(false));
    map.entry("properties_display")
        .or_insert_with(|| Value::String("visible".into()));
    map.entry("fold_heading")
        .or_insert_with(|| Value::Bool(true));
    map.entry("fold_indent")
        .or_insert_with(|| Value::Bool(true));
    map.entry("show_line_numbers")
        .or_insert_with(|| Value::Bool(false));
    map.entry("show_indentation_guides")
        .or_insert_with(|| Value::Bool(true));
    map.entry("spellcheck").or_insert_with(|| Value::Bool(true));
    map.entry("auto_pair_brackets")
        .or_insert_with(|| Value::Bool(true));
    map.entry("smart_indent_lists")
        .or_insert_with(|| Value::Bool(true));
    map.entry("paste_html_to_markdown")
        .or_insert_with(|| Value::Bool(true));

    // ── Files settings (app.json) ──
    map.entry("default_file_mode")
        .or_insert_with(|| Value::String("last".into()));
    map.entry("default_note_location")
        .or_insert_with(|| Value::String("vault".into()));
    map.entry("new_link_format")
        .or_insert_with(|| Value::String("shortest".into()));
    map.entry("auto_update_links")
        .or_insert_with(|| Value::Bool(false));
    map.entry("use_wikilinks")
        .or_insert_with(|| Value::Bool(true));
    map.entry("confirm_delete")
        .or_insert_with(|| Value::Bool(true));

    // ── Appearance settings (app.json) ──
    map.entry("show_inline_title")
        .or_insert_with(|| Value::Bool(true));
    map.entry("show_tab_title_bar")
        .or_insert_with(|| Value::Bool(true));

    // Folder for new notes when default_note_location is "specific" ("" = root).
    map.entry("new_note_folder")
        .or_insert_with(|| Value::String(String::new()));

    // ── Templates (app.json) ──
    map.entry("template_folder_location")
        .or_insert_with(|| Value::String(DEFAULT_TEMPLATE_FOLDER.to_owned()));
    map.entry("template_date_format")
        .or_insert_with(|| Value::String(DEFAULT_DATE_FORMAT.to_owned()));
    map.entry("template_time_format")
        .or_insert_with(|| Value::String(DEFAULT_TIME_FORMAT.to_owned()));
    // Default template applied to blank new notes ("" = none).
    map.entry("new_note_template")
        .or_insert_with(|| Value::String(String::new()));

    // ── Core plugin options (app.json) ──
    map.entry("note_composer_replacement")
        .or_insert_with(|| Value::String("link".to_owned()));
    map.entry("note_composer_template")
        .or_insert_with(|| Value::String(String::new()));
    map.entry("note_composer_confirm_merge")
        .or_insert_with(|| Value::Bool(true));

    map.entry("unique_note_folder")
        .or_insert_with(|| Value::String(String::new()));
    map.entry("unique_note_template")
        .or_insert_with(|| Value::String(String::new()));
    map.entry("unique_note_format")
        .or_insert_with(|| Value::String("YYYYMMDDHHmm".to_owned()));

    map.entry("webviewer_open_external_urls")
        .or_insert_with(|| Value::Bool(true));
    map.entry("webviewer_markdown_folder")
        .or_insert_with(|| Value::String(String::new()));
    // ── Periodic notes (app.json) ──
    for period in crate::periodic_notes::Period::all() {
        let p = period.as_str();
        map.entry(format!("periodic_{p}_enabled"))
            .or_insert_with(|| Value::Bool(true));
        map.entry(format!("periodic_{p}_format"))
            .or_insert_with(|| Value::String(period.default_format().to_owned()));
        map.entry(format!("periodic_{p}_folder"))
            .or_insert_with(|| Value::String(String::new()));
        map.entry(format!("periodic_{p}_template"))
            .or_insert_with(|| Value::String(String::new()));
    }
}

/// Load and merge the per-vault config. Reads `appearance.json` then `app.json`
/// and merges with **app winning** (`Object.assign({}, appearance, app)`),
/// then injects defaults for absent known keys. Missing files contribute `{}`.
///
/// Returns the merged map. Pure: no mutation of `AppState`.
pub fn load(root: &Path) -> Result<Map<String, Value>, SettingsError> {
    let mut merged = read_object(root, APPEARANCE_STEM)?;
    // app wins: extend appearance with app, overwriting on collision.
    let app = read_object(root, APP_STEM)?;
    for (k, v) in app {
        merged.insert(k, v);
    }
    inject_defaults(&mut merged);
    validate_config(&mut merged);
    Ok(merged)
}

/// Per-vault boolean keys and the default a non-bool value resets to. Keep in
/// step with `inject_defaults` (plus `rtl_interface`, which has no injected
/// default and is only written by the Interface toggle).
const BOOL_KEYS: &[(&str, bool)] = &[
    ("show_ribbon", true),
    ("always_focus_new_tabs", true),
    ("show_edit_mode_status", true),
    ("readable_line_length", true),
    ("strict_line_breaks", false),
    ("fold_heading", true),
    ("fold_indent", true),
    ("show_line_numbers", false),
    ("show_indentation_guides", true),
    ("spellcheck", true),
    ("auto_pair_brackets", true),
    ("smart_indent_lists", true),
    ("paste_html_to_markdown", true),
    ("auto_update_links", false),
    ("use_wikilinks", true),
    ("confirm_delete", true),
    ("show_inline_title", true),
    ("show_tab_title_bar", true),
    ("rtl_interface", false),
    ("rtl_content", false),
    ("indent_with_tabs", false),
];

/// Per-vault enum keys: (key, allowed values, default = first entry). The
/// allowed sets are exactly the Settings `<select>` option values.
const ENUM_KEYS: &[(&str, &[&str])] = &[
    ("default_view_mode", &["editing", "reading", "source"]),
    ("default_edit_mode", &["live_preview", "source"]),
    ("properties_display", &["visible", "source", "hidden"]),
    ("default_file_mode", &["last", "new_tab"]),
    ("default_note_location", &["vault", "current", "specific"]),
    ("new_link_format", &["shortest", "relative", "absolute"]),
    ("reduce_motion", &["auto", "on", "off"]),
];

/// Bound what a webview write may persist. Unknown keys stay allowed (a newer
/// build's settings must survive), so their shape and size are what is checked.
pub fn check_entry_size(key: &str, value: &Value) -> Result<(), String> {
    const MAX_KEY_LEN: usize = 128;
    const MAX_VALUE_LEN: usize = 64 * 1024;
    let key_ok = !key.is_empty()
        && key.len() <= MAX_KEY_LEN
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c));
    if !key_ok {
        return Err("invalid config key".into());
    }
    if value.to_string().len() > MAX_VALUE_LEN {
        return Err(format!("config value for {key} is too large"));
    }
    Ok(())
}

/// Validate & sanitize a merged per-vault config map. Each known key whose
/// value fails its type/range check is reset to its default with a warning
/// on stderr — this turns a hostile or corrupted `.jasper/*.json` from a
/// synced vault into a harmless, safe-to-use config instead of silently
/// shipping arbitrary values to the frontend (CSS injection, type-coercion
/// vulnerabilities). Unknown keys pass through unmodified for forward-compat.
pub fn validate_config(merged: &mut Map<String, Value>) {
    for &(key, default) in BOOL_KEYS {
        if merged.get(key).is_some_and(|v| !v.is_boolean()) {
            eprintln!("[vault_config] invalid {key}, using default");
            merged.insert(key.into(), Value::Bool(default));
        }
    }
    for &(key, allowed) in ENUM_KEYS {
        let ok = merged
            .get(key)
            .map(|v| v.as_str().is_some_and(|s| allowed.contains(&s)));
        if ok == Some(false) {
            eprintln!("[vault_config] invalid {key}, using default");
            merged.insert(key.into(), Value::String(allowed[0].to_owned()));
        }
    }
    // accent_color: #rgb or #rrggbb only. Matches the frontend's
    // _HEX_COLOR_RE; <input type=color> cannot represent alpha, so an 8-digit
    // value would pass here and then be silently dropped by the UI.
    if let Some(v) = merged.get("accent_color") {
        let ok = v.as_str().is_some_and(|s| {
            (s.len() == 4 || s.len() == 7)
                && s.starts_with('#')
                && s[1..].chars().all(|c| c.is_ascii_hexdigit())
        });
        if !ok {
            eprintln!("[vault_config] invalid accent_color, using default");
            merged.insert(
                "accent_color".into(),
                Value::String(DEFAULT_ACCENT.to_owned()),
            );
        }
    }
    // font_size: must be an integer in 8..=72.
    if let Some(v) = merged.get("font_size") {
        let ok = v.as_u64().is_some_and(|n| (8..=72).contains(&n));
        if !ok {
            eprintln!("[vault_config] invalid font_size, using default");
            merged.insert("font_size".into(), Value::Number(DEFAULT_FONT_SIZE.into()));
        }
    }
    // reading_font_preset: must be one of sans, serif, mono.
    if let Some(v) = merged.get("reading_font_preset") {
        let ok = v
            .as_str()
            .map(|s| matches!(s, "sans" | "serif" | "mono"))
            .unwrap_or(false);
        if !ok {
            eprintln!("[vault_config] invalid reading_font_preset, using default");
            merged.insert(
                "reading_font_preset".into(),
                Value::String("sans".to_owned()),
            );
        }
    }
    // excluded_files: a bounded list of bounded strings (matched per file).
    if let Some(v) = merged.get("excluded_files") {
        let ok = v.as_array().is_some_and(|list| {
            list.len() <= 200
                && list
                    .iter()
                    .all(|p| p.as_str().is_some_and(|p| p.len() <= 500))
        });
        if !ok {
            eprintln!("[vault_config] invalid excluded_files, using default");
            merged.insert("excluded_files".into(), Value::Array(Vec::new()));
        }
    }
    // Font slots: empty (system default) or a conservative family name. The
    // value reaches a CSS custom property; mirror the frontend allowlist
    // (letters/numbers/space/_.-()'") with a length bound.
    for key in ["font_family", "interface_font", "monospace_font"] {
        let Some(v) = merged.get(key) else {
            continue;
        };
        let ok = v.as_str().is_some_and(|s| {
            s.chars().count() <= 100
                && s.chars().all(|c| {
                    c.is_alphanumeric()
                        || matches!(c, ' ' | '_' | '.' | '-' | '(' | ')' | '\'' | '"')
                })
        });
        if !ok {
            eprintln!("[vault_config] invalid {key}, using default");
            merged.insert(key.into(), Value::String(String::new()));
        }
    }
    // delete_mode: must be one of the three known strings.
    if let Some(v) = merged.get("delete_mode") {
        let ok = v
            .as_str()
            .map(|s| matches!(s, "permanent" | "trash" | "system"))
            .unwrap_or(false);
        if !ok {
            eprintln!("[vault_config] invalid delete_mode, using default");
            merged.insert(
                "delete_mode".into(),
                Value::String(DEFAULT_DELETE_MODE.to_owned()),
            );
        }
    }
    // attachment_default_location: one of the three known storage modes.
    if let Some(v) = merged.get("attachment_default_location") {
        let ok = v
            .as_str()
            .map(|s| matches!(s, "vault" | "current" | "subfolder"))
            .unwrap_or(false);
        if !ok {
            eprintln!("[vault_config] invalid attachment_default_location, using default");
            merged.insert(
                "attachment_default_location".into(),
                Value::String(DEFAULT_ATTACHMENT_LOCATION.to_owned()),
            );
        }
    }
    // attachment_subfolder_path: a safe vault-relative folder — no traversal,
    // no absolute/backslash paths, no empty segments, bounded length. The
    // backend `resolve_in_vault` is the hard backstop; this rejects a hostile
    // synced value early and keeps the frontend from building nonsense paths.
    if let Some(v) = merged.get("attachment_subfolder_path") {
        let ok = v.as_str().map(is_safe_subfolder).unwrap_or(false);
        if !ok {
            eprintln!("[vault_config] invalid attachment_subfolder_path, using default");
            merged.insert(
                "attachment_subfolder_path".into(),
                Value::String(DEFAULT_ATTACHMENT_SUBFOLDER.to_owned()),
            );
        }
    }
    // attachment_file_format: non-empty, bounded, single path segment (no `/`,
    // `\\`, or `..`) — it names a file, not a path.
    if let Some(v) = merged.get("attachment_file_format") {
        let ok = v
            .as_str()
            .map(|s| {
                !s.is_empty()
                    && s.len() <= 128
                    && !s.contains('/')
                    && !s.contains('\\')
                    && !s.contains("..")
            })
            .unwrap_or(false);
        if !ok {
            eprintln!("[vault_config] invalid attachment_file_format, using default");
            merged.insert(
                "attachment_file_format".into(),
                Value::String(DEFAULT_ATTACHMENT_FORMAT.to_owned()),
            );
        }
    }
    // new_note_folder: empty string (vault root) or safe subfolder path.
    if let Some(v) = merged.get("new_note_folder") {
        let ok = v
            .as_str()
            .map(|s| s.is_empty() || is_safe_subfolder(s))
            .unwrap_or(false);
        if !ok {
            eprintln!("[vault_config] invalid new_note_folder, using default");
            merged.insert("new_note_folder".into(), Value::String(String::new()));
        }
    }
    // template_folder_location: empty string (none) or safe subfolder path.
    if let Some(v) = merged.get("template_folder_location") {
        let ok = v
            .as_str()
            .map(|s| s.is_empty() || is_safe_subfolder(s))
            .unwrap_or(false);
        if !ok {
            eprintln!("[vault_config] invalid template_folder_location, using default");
            merged.insert(
                "template_folder_location".into(),
                Value::String(DEFAULT_TEMPLATE_FOLDER.to_owned()),
            );
        }
    }
    // template_date_format / template_time_format: non-empty, bounded string.
    if let Some(v) = merged.get("template_date_format") {
        let ok = v
            .as_str()
            .map(|s| !s.is_empty() && s.len() <= 64)
            .unwrap_or(false);
        if !ok {
            eprintln!("[vault_config] invalid template_date_format, using default");
            merged.insert(
                "template_date_format".into(),
                Value::String(DEFAULT_DATE_FORMAT.to_owned()),
            );
        }
    }
    if let Some(v) = merged.get("template_time_format") {
        let ok = v
            .as_str()
            .map(|s| !s.is_empty() && s.len() <= 64)
            .unwrap_or(false);
        if !ok {
            eprintln!("[vault_config] invalid template_time_format, using default");
            merged.insert(
                "template_time_format".into(),
                Value::String(DEFAULT_TIME_FORMAT.to_owned()),
            );
        }
    }
    // new_note_template: "" (none) or a vault-relative `.md` path. Reaches
    // `expand_template` -> `resolve_in_vault` (the hard backstop), but a
    // hostile synced value is rejected here so it never reaches the UI.
    if let Some(v) = merged.get("new_note_template") {
        if !v.as_str().is_some_and(is_valid_note_template) {
            eprintln!("[vault_config] invalid new_note_template, using default");
            merged.insert("new_note_template".into(), Value::String(String::new()));
        }
    }
    if let Some(v) = merged.get("note_composer_replacement") {
        let ok = v
            .as_str()
            .is_some_and(|s| matches!(s, "link" | "embed" | "none"));
        if !ok {
            merged.insert(
                "note_composer_replacement".into(),
                Value::String("link".to_owned()),
            );
        }
    }
    for key in ["note_composer_template", "unique_note_template"] {
        if let Some(v) = merged.get(key) {
            if !v.as_str().is_some_and(is_valid_template_ref) {
                merged.insert(key.into(), Value::String(String::new()));
            }
        }
    }
    for key in ["unique_note_folder", "webviewer_markdown_folder"] {
        if let Some(v) = merged.get(key) {
            let ok = v
                .as_str()
                .is_some_and(|s| s.is_empty() || is_safe_subfolder(s));
            if !ok {
                merged.insert(key.into(), Value::String(String::new()));
            }
        }
    }
    if let Some(v) = merged.get("unique_note_format") {
        let ok = v.as_str().is_some_and(|s| {
            !s.is_empty()
                && s.chars().count() <= 64
                && !s.chars().any(|c| c.is_control())
                && !s.contains('/')
                && !s.contains('\\')
        });
        if !ok {
            merged.insert(
                "unique_note_format".into(),
                Value::String("YYYYMMDDHHmm".to_owned()),
            );
        }
    }
    for (key, default_val) in [
        ("note_composer_confirm_merge", true),
        ("webviewer_open_external_urls", true),
    ] {
        if let Some(v) = merged.get(key) {
            if !v.is_boolean() {
                merged.insert(key.into(), Value::Bool(default_val));
            }
        }
    }
    // periodic_<period>_{enabled,format,folder,template}
    for period in crate::periodic_notes::Period::all() {
        let p = period.as_str();
        let enabled_key = format!("periodic_{p}_enabled");
        if let Some(v) = merged.get(&enabled_key) {
            if !v.is_boolean() {
                eprintln!("[vault_config] invalid {enabled_key}, using default");
                merged.insert(enabled_key, Value::Bool(true));
            }
        }
        let format_key = format!("periodic_{p}_format");
        if let Some(v) = merged.get(&format_key) {
            let ok = v
                .as_str()
                .is_some_and(crate::periodic_notes::is_valid_periodic_format);
            if !ok {
                eprintln!("[vault_config] invalid {format_key}, using default");
                merged.insert(
                    format_key,
                    Value::String(period.default_format().to_owned()),
                );
            }
        }
        let folder_key = format!("periodic_{p}_folder");
        if let Some(v) = merged.get(&folder_key) {
            let ok = v.as_str().is_some_and(|s| {
                s.is_empty() || (is_safe_subfolder(s) && !s.split('/').any(|c| c.starts_with('.')))
            });
            if !ok {
                eprintln!("[vault_config] invalid {folder_key}, using default");
                merged.insert(folder_key, Value::String(String::new()));
            }
        }
        let tpl_key = format!("periodic_{p}_template");
        if let Some(v) = merged.get(&tpl_key) {
            if !v.as_str().is_some_and(is_valid_note_template) {
                eprintln!("[vault_config] invalid {tpl_key}, using default");
                merged.insert(tpl_key, Value::String(String::new()));
            }
        }
    }
}

/// Empty, or a safe vault-relative template path (with or without `.md`).
fn is_valid_template_ref(s: &str) -> bool {
    s.is_empty() || (is_safe_subfolder(s) && !s.contains(':') && !s.split('/').any(|c| c == "."))
}

/// Empty, or a safe relative path (see [`is_safe_subfolder`]) ending in `.md`
/// with no `:` (Windows drive / NTFS ADS) and no `.` segments.
fn is_valid_note_template(s: &str) -> bool {
    s.is_empty()
        || (is_safe_subfolder(s)
            && !s.contains(':')
            && !s.split('/').any(|c| c == ".")
            && s.to_ascii_lowercase().ends_with(".md"))
}

/// A safe vault-relative subfolder: non-empty, bounded, forward-slashed,
/// no absolute prefix, no `:`, no `\0`, no `..`/empty/backslash segments, no
/// hidden dot-prefixed segments (`.jasper`, `.git`, `.obsidian`), and no
/// Windows filename hazards.
fn is_safe_subfolder(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with('/')
        && !s.contains('\\')
        && !s.contains(':')
        && !s.contains('\0')
        && !s.split('/').any(|c| {
            c.is_empty()
                || c == ".."
                || c.starts_with('.')
                || crate::security::validate_component_name(std::ffi::OsStr::new(c)).is_err()
        })
}

/// Partition the merged map and write `appearance.json` + `app.json`
/// atomically. Creates `.jasper/` if absent. See module docs for the
/// sequential-write atomicity caveat.
pub fn split_save(root: &Path, merged: &Map<String, Value>) -> Result<(), SettingsError> {
    let mut appearance = Map::new();
    let mut app = Map::new();
    for (k, v) in merged {
        if APPEARANCE_KEYS.contains(&k.as_str()) {
            appearance.insert(k.clone(), v.clone());
        } else {
            app.insert(k.clone(), v.clone());
        }
    }
    write_object(root, APPEARANCE_STEM, &appearance)?;
    write_object(root, APP_STEM, &app)?;
    Ok(())
}

/// Pretty-print an object map and atomic-write it (temp-then-rename).
fn write_object(root: &Path, name: &str, map: &Map<String, Value>) -> Result<(), SettingsError> {
    let path = vault_config_path(root, name);
    let json = serde_json::to_string_pretty(map)?;
    atomic_write_json(&path, &json)
}

/// Seed `.jasper/appearance.json` with defaults the first time a vault is
/// opened (so the file exists and is writable from the start). If it already
/// exists this is a no-op. The optional `legacy` map (lifted from a pre-card
/// global `jasper.json`) overrides the hardcoded defaults on a one-time
/// upgrade, preserving an existing user's look.
pub fn seed_defaults(
    root: &Path,
    legacy: Option<&Map<String, Value>>,
) -> Result<(), SettingsError> {
    let path = vault_config_path(root, APPEARANCE_STEM);
    if path.exists() {
        return Ok(());
    }
    // Start from the single source of truth for defaults (`inject_defaults`)
    // rather than a second, hand-maintained copy of the accent/font values —
    // a future default added there would otherwise silently stay missing from
    // the on-disk seed file.
    let mut defaults = Map::new();
    inject_defaults(&mut defaults);
    let mut appearance = Map::new();
    for key in APPEARANCE_KEYS {
        if let Some(v) = defaults.get(*key) {
            appearance.insert((*key).to_owned(), v.clone());
        }
    }
    // One-time upgrade lift: keep the user's pre-card global look.
    if let Some(leg) = legacy {
        for key in APPEARANCE_KEYS {
            if let Some(v) = leg.get(*key).cloned() {
                appearance.insert((*key).to_owned(), v);
            }
        }
    }
    write_object(root, APPEARANCE_STEM, &appearance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_core_plugin_vault_config_keys() {
        let mut m = Map::new();
        inject_defaults(&mut m);
        assert_eq!(m["note_composer_replacement"], "link");
        assert_eq!(m["note_composer_confirm_merge"], true);
        assert_eq!(m["unique_note_format"], "YYYYMMDDHHmm");
        assert_eq!(m["webviewer_open_external_urls"], true);

        m.insert(
            "note_composer_replacement".into(),
            Value::String("bogus".into()),
        );
        m.insert(
            "note_composer_template".into(),
            Value::String("../evil.md".into()),
        );
        m.insert(
            "unique_note_folder".into(),
            Value::String("/abs/dir".into()),
        );
        m.insert("unique_note_format".into(), Value::String("YYYY/MM".into()));
        m.insert(
            "webviewer_open_external_urls".into(),
            Value::String("yes".into()),
        );
        m.insert(
            "webviewer_markdown_folder".into(),
            Value::String("a\\b".into()),
        );
        validate_config(&mut m);

        assert_eq!(m["note_composer_replacement"], "link");
        assert_eq!(m["note_composer_template"], "");
        assert_eq!(m["unique_note_folder"], "");
        assert_eq!(m["unique_note_format"], "YYYYMMDDHHmm");
        assert_eq!(m["webviewer_open_external_urls"], true);
        assert_eq!(m["webviewer_markdown_folder"], "");
    }

    #[test]
    fn periodic_defaults_and_sanitization() {
        let mut map = Map::new();
        inject_defaults(&mut map);
        assert_eq!(map["periodic_daily_enabled"], Value::Bool(true));
        assert_eq!(
            map["periodic_daily_format"],
            Value::String("YYYY-MM-DD".into())
        );
        assert_eq!(
            map["periodic_weekly_format"],
            Value::String("GGGG-[W]WW".into())
        );
        assert_eq!(
            map["periodic_monthly_format"],
            Value::String("YYYY-MM".into())
        );
        assert_eq!(
            map["periodic_quarterly_format"],
            Value::String("YYYY-[Q]Q".into())
        );

        map.insert(
            "periodic_weekly_enabled".into(),
            Value::String("yes".into()),
        );
        map.insert(
            "periodic_weekly_format".into(),
            Value::String("../bad".into()),
        );
        map.insert(
            "periodic_monthly_folder".into(),
            Value::String("../../etc".into()),
        );
        map.insert(
            "periodic_quarterly_template".into(),
            Value::String("bad.txt".into()),
        );
        validate_config(&mut map);

        assert_eq!(map["periodic_weekly_enabled"], Value::Bool(true));
        assert_eq!(
            map["periodic_weekly_format"],
            Value::String("GGGG-[W]WW".into())
        );
        assert_eq!(map["periodic_monthly_folder"], Value::String(String::new()));
        map.insert(
            "periodic_daily_folder".into(),
            Value::String(".jasper/plugins/x".into()),
        );
        validate_config(&mut map);
        assert_eq!(map["periodic_daily_folder"], Value::String(String::new()));
        assert_eq!(
            map["periodic_quarterly_template"],
            Value::String(String::new())
        );
    }
}
