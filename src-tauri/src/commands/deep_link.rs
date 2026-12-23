//! Tauri glue for `jasper://` deep links. Parsing/validation is pure and
//! lives in [`crate::deep_link`].
//!
//! Delivery: OS-originated links (macOS `RunEvent::Opened`, Windows/Linux
//! argv on cold start or via single-instance) go through the SAME
//! primary-window queue as OS file opens (`deliver_to_primary`), so a
//! cold-start link waits for the frontend to drain it. In-app clicks on
//! `jasper://` / `obsidian://` links call [`handle_deep_link`], which returns
//! the events for the calling window to dispatch itself.
//! Either way a link to a vault open in another window goes to that window: a
//! vault is open in one window only, so no other one can switch to it.
//!
//! Every link becomes ONE `cli://deep-link` event whose payload names the
//! target vault id (or null = the vault active when it is handled). The
//! frontend (`src/js/core/deep_link.js`) switches vault only when needed,
//! then opens/creates/searches. `path=` (absolute path) links reuse the
//! file-association route and are honored only from the OS, never from a
//! link inside a (possibly synced, untrusted) note.

use crate::session::Session;
use tauri::{AppHandle, Manager};

use crate::cli::resolve_vault_by_basename;
use crate::config::{resolve_vault, GlobalConfig};
use crate::deep_link::{is_jasper_uri, parse, DeepLink};
use crate::external_open::{arg_to_path, validate_openable_file, OpenEvent};
use crate::{AppState, VaultError};

use super::external_open::{
    deliver_to_primary, delivery_target, handle_os_open, vault_named_by, window_for_vault,
};

pub(crate) const DEEP_LINK_EVENT: &str = "cli://deep-link";

/// Resolve `vault=` (exact id/path, then folder basename, like the CLI).
/// An explicit vault that matches nothing is an error, never a silent
/// fallback to the active vault.
fn resolve_link_vault(cfg: &GlobalConfig, vault: Option<&str>) -> Result<Option<String>, String> {
    match vault {
        None => Ok(None),
        Some(v) => resolve_vault(cfg, v)
            .or_else(|| resolve_vault_by_basename(cfg, v))
            .map(|(id, _)| Some(id))
            .ok_or_else(|| format!("no registered vault named \"{v}\"")),
    }
}

/// Build the `cli://deep-link` event for a non-`path=` link.
pub(crate) fn link_event(cfg: &GlobalConfig, link: &DeepLink) -> Result<OpenEvent, String> {
    let vault_id = resolve_link_vault(cfg, link.vault())?;
    let payload = match link {
        DeepLink::Open { file, subpath, .. } => serde_json::json!({
            "action": "open", "vault_id": vault_id, "file": file, "subpath": subpath,
        }),
        DeepLink::New {
            file,
            content,
            mode,
            silent,
            subpath,
            ..
        } => serde_json::json!({
            "action": "new", "vault_id": vault_id, "file": file, "content": content,
            "mode": mode, "silent": silent, "subpath": subpath,
        }),
        DeepLink::Search { query, .. } => serde_json::json!({
            "action": "search", "vault_id": vault_id, "query": query,
        }),
        DeepLink::Periodic { period, date, .. } => serde_json::json!({
            "action": "periodic", "vault_id": vault_id, "period": period, "date": date,
        }),
    };
    Ok((DEEP_LINK_EVENT, payload.to_string()))
}

fn path_of(link: &DeepLink) -> Option<&str> {
    match link {
        DeepLink::Open { path: Some(p), .. } => Some(p),
        _ => None,
    }
}

/// In-app click on a `jasper://` or `obsidian://` link. Returns the events
/// for the calling window to dispatch (same shape as `open_external_file`), or
/// none when another window has the vault and got them instead.
#[tauri::command]
pub fn handle_deep_link(
    url: String,
    state: Session,
    app: AppHandle,
) -> Result<Vec<(String, String)>, VaultError> {
    let link = parse(&url, true).map_err(VaultError::InvalidPath)?;
    if path_of(&link).is_some() {
        return Err(VaultError::InvalidPath(
            "links to absolute paths only open from outside Jasper".into(),
        ));
    }
    let cfg = state.config.lock().unwrap().clone();
    let (name, payload) = link_event(&cfg, &link).map_err(VaultError::InvalidPath)?;
    if let (Some(app_state), Some(id)) =
        (app.try_state::<AppState>(), vault_named_by(name, &payload))
    {
        let holder = window_for_vault(&app, &app_state, &id);
        if holder.is_some_and(|label| label != state.label) {
            deliver_to_primary(&app, &app_state, vec![(name, payload)], &[]);
            return Ok(Vec::new());
        }
    }
    Ok(vec![(name.to_string(), payload)])
}

/// Split a batch by the window each link goes to, keeping the order.
fn group_by_target(
    events: Vec<OpenEvent>,
    target_of: impl Fn(&OpenEvent) -> String,
) -> Vec<Vec<OpenEvent>> {
    let mut groups: Vec<(String, Vec<OpenEvent>)> = Vec::new();
    for event in events {
        let target = target_of(&event);
        match groups.iter_mut().find(|(t, _)| *t == target) {
            Some((_, group)) => group.push(event),
            None => groups.push((target, vec![event])),
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
}

/// Show a native OS confirmation dialog for a `jasper://` deep-link write so
/// injected vault CSS in the webview cannot redress or disguise the prompt.
#[tauri::command]
pub async fn confirm_deep_link_write(
    app: AppHandle,
    state: Session,
    path: String,
    mode: String,
) -> Result<bool, VaultError> {
    crate::commands::helpers::blocking(move || {
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
        let action = match mode.as_str() {
            "append" => "append to",
            "prepend" => "prepend to",
            "overwrite" => "overwrite",
            _ => "create",
        };
        let message = format!("A link asked Jasper to {action}:\n\n{path}\n\nAllow this write?");
        let mut dialog = app
            .dialog()
            .message(message)
            .title("Allow link write?")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Allow".into(),
                "Cancel".into(),
            ));
        if let Some(window) = app.get_webview_window(&state.label) {
            dialog = dialog.parent(&window);
        }
        Ok(dialog.blocking_show())
    })
    .await
}

/// Route OS-delivered `jasper://` URLs. Returns true if any argument was a
/// deep link (so the caller skips CLI-style argv dispatch for this launch).
pub(crate) fn handle_os_deep_links(app: &AppHandle, urls: &[String]) -> bool {
    let urls: Vec<&String> = urls.iter().filter(|u| is_jasper_uri(u)).collect();
    if urls.is_empty() {
        return false;
    }
    let Some(state) = app.try_state::<AppState>() else {
        return true;
    };
    let mut events = Vec::new();
    let mut errors = Vec::new();
    for raw in urls {
        let link = match parse(raw, false) {
            Ok(l) => l,
            Err(e) => {
                errors.push(e);
                continue;
            }
        };
        if let Some(p) = path_of(&link) {
            match arg_to_path(p, None).and_then(|p| validate_openable_file(&p)) {
                Some(file) => handle_os_open(app, vec![file]),
                None => errors.push("not an existing .md, .markdown, .base or .canvas file".into()),
            }
            continue;
        }
        let cfg = state.config.lock().unwrap().clone();
        match link_event(&cfg, &link) {
            Ok(ev) => events.push(ev),
            Err(e) => errors.push(e),
        }
    }
    // Nothing left to say (only `path=` links, already delivered): asking for
    // the primary window now could cover the one that opened the file.
    if !errors.is_empty() {
        deliver_to_primary(app, &state, Vec::new(), &errors);
    }
    for group in group_by_target(events, |ev| {
        delivery_target(app, &state, std::slice::from_ref(ev))
    }) {
        deliver_to_primary(app, &state, group, &[]);
    }
    true
}

/// Windows/Linux: deep links arrive as argv (argv[0] is the binary).
pub(crate) fn deep_links_from_args(argv: &[String]) -> Vec<String> {
    argv.iter()
        .skip(1)
        .filter(|a| is_jasper_uri(a))
        .cloned()
        .collect()
}

/// macOS `RunEvent::Opened`: custom-scheme URLs (file URLs are handled by
/// `external_open::handle_opened_urls`).
#[cfg(target_os = "macos")]
pub(crate) fn handle_opened_urls(app: &AppHandle, urls: &[tauri::Url]) {
    let links: Vec<String> = urls
        .iter()
        .filter(|u| u.scheme().eq_ignore_ascii_case("jasper"))
        .map(|u| u.to_string())
        .collect();
    handle_os_deep_links(app, &links);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::VaultEntry;

    fn cfg() -> GlobalConfig {
        let mut c = GlobalConfig::default();
        c.vaults.insert(
            "abc123".into(),
            VaultEntry {
                path: "/tmp/Work Notes".into(),
                ts: 0,
                open: false,
                temporary: false,
            },
        );
        c
    }

    #[test]
    fn event_carries_resolved_vault_by_name_or_id() {
        for v in ["Work%20Notes", "work%20notes", "abc123"] {
            let l = parse(&format!("jasper://open?vault={v}&file=A%23H"), false).unwrap();
            let (name, p) = link_event(&cfg(), &l).unwrap();
            assert_eq!(name, DEEP_LINK_EVENT);
            let j: serde_json::Value = serde_json::from_str(&p).unwrap();
            assert_eq!(j["vault_id"], "abc123");
            assert_eq!(j["file"], "A");
            assert_eq!(j["subpath"], "H");
        }
    }

    #[test]
    fn unknown_vault_is_error_and_missing_vault_is_null() {
        let l = parse("jasper://search?vault=Nope&query=x", false).unwrap();
        assert!(link_event(&cfg(), &l).is_err());
        let l = parse("jasper://new?name=X&content=hi&append", false).unwrap();
        let (_, p) = link_event(&cfg(), &l).unwrap();
        let j: serde_json::Value = serde_json::from_str(&p).unwrap();
        assert!(j["vault_id"].is_null());
        assert_eq!(j["mode"], "append");
        assert_eq!(j["file"], "X.md");
    }

    #[test]
    fn an_event_names_the_vault_it_is_for() {
        let named = |link: &str| {
            let (name, p) = link_event(&cfg(), &parse(link, false).unwrap()).unwrap();
            vault_named_by(name, &p)
        };
        for link in [
            "jasper://open?vault=abc123&file=A",
            "jasper://new?vault=abc123&name=X",
            "jasper://search?vault=abc123&query=x",
            "jasper://daily?vault=abc123",
        ] {
            assert_eq!(named(link).as_deref(), Some("abc123"), "{link}");
        }
        assert_eq!(named("jasper://open?file=A"), None);
        assert_eq!(
            vault_named_by("cli://open-vault", "\"abc123\"").as_deref(),
            Some("abc123")
        );
        // Follows an open-vault in its batch; it does not choose the window.
        let open_file = r#"{"vault_id":"abc123","rel_path":"A.md"}"#;
        assert_eq!(vault_named_by("cli://open-file", open_file), None);
        assert_eq!(vault_named_by(DEEP_LINK_EVENT, "not json"), None);
    }

    #[test]
    fn links_to_several_vaults_are_grouped_by_window_in_order() {
        let ev = |id: &str| (DEEP_LINK_EVENT, format!(r#"{{"vault_id":"{id}"}}"#));
        let groups = group_by_target(vec![ev("a"), ev("b"), ev("a2")], |(n, p)| {
            vault_named_by(n, p).unwrap()[..1].to_owned()
        });
        assert_eq!(groups, vec![vec![ev("a"), ev("a2")], vec![ev("b")]]);
        assert!(group_by_target(Vec::new(), |_| String::new()).is_empty());
    }

    #[test]
    fn argv_filter_skips_binary_and_non_links() {
        let argv: Vec<String> = [
            "jasper://open",
            "jasper://open?file=a",
            "/x.md",
            "JASPER://search",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            deep_links_from_args(&argv),
            vec!["jasper://open?file=a", "JASPER://search"]
        );
    }
}
