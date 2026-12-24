//! `requestUrl` for plugins, the questions it can raise, and the list in
//! Settings > Community plugins (rules: [`crate::plugin_net`]).
//!
//! The page may ask, block and revoke. Whatever loosens a rule (allowing,
//! unblocking, turning "ask first" off) goes through a native dialog, because
//! any enabled plugin can call these commands.

use std::sync::Arc;

use jasper_core::security::single_line_display;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{
    DialogExt, MessageDialogBuilder, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
};

use super::helpers::blocking;
use super::plugins::{
    base64_encode, plugin_http_agent, plugin_http_stream_agent, send_plugin_request,
    send_plugin_request_stream, validate_http_url, PluginHttpRequest, PluginHttpResponse,
    MAX_HTTP_REDIRECTS,
};
use crate::plugin_net::{
    Answer, ConnectionsView, Gate, PluginPermissions, Refusal, Target, Verdict,
};
use crate::session::{emit_to_session, Session, VaultSession};
use crate::{GlobalConfig, SettingsError, VaultError};

pub(super) const HTTP_STREAM_EVENT: &str = "plugin://http-stream";

const ALWAYS: &str = "Always Allow";
const FOR_NOW: &str = "Allow for Now";
const NO: &str = "Don't Allow";

/// Blocked hosts kept per vault: the page can add to the list unasked.
const MAX_BLOCKED: usize = 1000;

/// One question at a time. Async, so waiting requests hold no thread: a
/// plugin that polls would otherwise use up the pool all vault IO runs on.
static ASKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn saved_for(state: &VaultSession, vault_id: &str) -> PluginPermissions {
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.plugin_permissions
        .get(vault_id)
        .cloned()
        .unwrap_or_default()
}

/// The claimed id if it names a plugin trusted in this vault, else empty.
/// Keeps made-up names out of the list and out of the dialog.
fn known_plugin(cfg: &GlobalConfig, vault_id: &str, claimed: Option<&str>) -> String {
    claimed
        .filter(|id| {
            cfg.approved_plugins
                .get(vault_id)
                .is_some_and(|set| set.contains(*id))
        })
        .unwrap_or_default()
        .to_owned()
}

/// Whether the whole request may run again after a question. Nothing was sent
/// before the first hop; after it, only requests that change nothing repeat.
fn may_retry(refusal: &Refusal, method: Option<&str>) -> bool {
    let method = method.map(str::trim).unwrap_or_default();
    refusal.first_hop
        || method.is_empty()
        || ["GET", "HEAD"]
            .iter()
            .any(|m| method.eq_ignore_ascii_case(m))
}

fn connect_message(plugin: &str, refusal: &Refusal) -> String {
    let plugin = match single_line_display(plugin) {
        p if p.is_empty() => "unknown".to_owned(),
        p => p,
    };
    let address = single_line_display(&refusal.target.key());
    let (what, address, why) = match refusal.local {
        Some(ip) => (
            "A plugin wants to connect to your computer or your local network.",
            format!("{address} ({ip})"),
            "Programs and devices there often trust such connections without a password.",
        ),
        None => (
            "A plugin wants to connect to an address you have not allowed yet.",
            address,
            "It can send anything in this vault there.",
        ),
    };
    format!(
        "{what}\n\nPlugin: {plugin}\nAddress: {address}\n\n{why} Other enabled \
         plugins could use this permission too."
    )
}

/// Only the exact label of a button grants; closing the dialog does not.
fn answer_of(result: &MessageDialogResult) -> Answer {
    match result {
        MessageDialogResult::Custom(label) if label == ALWAYS => Answer::Always,
        MessageDialogResult::Custom(label) if label == FOR_NOW => Answer::ForNow,
        _ => Answer::No,
    }
}

fn dialog(
    app: &AppHandle,
    state: &VaultSession,
    title: &str,
    message: String,
) -> MessageDialogBuilder<tauri::Wry> {
    let dialog = app
        .dialog()
        .message(message)
        .title(title)
        .kind(MessageDialogKind::Warning);
    match app.get_webview_window(&state.label) {
        Some(window) => dialog.parent(&window),
        None => dialog,
    }
}

/// Shared prompt/retry handler for both `plugin_request_url` and
/// `plugin_request_url_stream`. Returns `Ok(true)` to retry the attempt.
async fn handle_refusal(
    app: &AppHandle,
    state: &VaultSession,
    vault_id: &str,
    net: &Arc<crate::plugin_net::NetSession>,
    plugin: &str,
    method: Option<&str>,
    refusal: &Refusal,
) -> Result<(), VaultError> {
    let refused = VaultError::Io(refusal.to_string());
    if refusal.verdict != Verdict::Ask || !may_retry(refusal, method) {
        return Err(refused);
    }
    let _one_at_a_time = ASKING.lock().await;
    if !Arc::ptr_eq(net, &state.plugin_net()) {
        return Err(VaultError::NoVault);
    }
    let saved = saved_for(state, vault_id);
    if net.verdict(&saved, plugin, &refusal.target, refusal.local.is_some()) == Verdict::Ask {
        let message = connect_message(plugin, refusal);
        let buttons =
            MessageDialogButtons::YesNoCancelCustom(FOR_NOW.into(), ALWAYS.into(), NO.into());
        let ask = dialog(app, state, "Allow this connection?", message).buttons(buttons);
        let answer = blocking(move || answer_of(&ask.blocking_show_with_result())).await;
        net.remember(plugin, &refusal.target, answer);
        if answer == Answer::Always {
            update(app, state, vault_id, |saved| {
                saved
                    .connect
                    .entry(plugin.to_owned())
                    .or_default()
                    .insert(refusal.target.key());
            })
            .map_err(|e| VaultError::Io(e.to_string()))?;
        }
    }
    Ok(())
}

/// Execute an HTTP(S) request from Rust on behalf of a trusted plugin's
/// `requestUrl()` call so webview CSP `connect-src` remains locked down.
/// `plugin_id` is what the page says; see [`crate::plugin_net`].
#[tauri::command]
pub async fn plugin_request_url(
    app: AppHandle,
    state: Session,
    req: PluginHttpRequest,
    plugin_id: Option<String>,
    worker_token: Option<String>,
) -> Result<PluginHttpResponse, VaultError> {
    validate_http_url(&req.url)?;
    let vault_id = state.active_vault_id().ok_or(VaultError::NoVault)?;
    let worker = super::plugin_worker::resolve_worker_token(&state, worker_token.as_deref())?;
    let net = state.plugin_net();
    let plugin = match &worker {
        Some(w) => w.plugin_id.clone(),
        None => {
            let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            known_plugin(&cfg, &vault_id, plugin_id.as_deref())
        }
    };
    let req = Arc::new(req);
    let mut last = None;
    for _ in 0..=MAX_HTTP_REDIRECTS + 1 {
        let gate = Gate::with_ceiling(
            Arc::clone(&net),
            saved_for(&state, &vault_id),
            &plugin,
            worker.clone(),
        );
        let (attempt, body) = (Arc::clone(&gate), Arc::clone(&req));
        let result =
            blocking(move || send_plugin_request(&plugin_http_agent(attempt), &body)).await;
        let Some(refusal) = gate.refusal() else {
            return result;
        };
        handle_refusal(
            &app,
            &state,
            &vault_id,
            &net,
            &plugin,
            req.method.as_deref(),
            &refusal,
        )
        .await?;
        last = Some(VaultError::Io(refusal.to_string()));
    }
    Err(last.unwrap_or(VaultError::NotFound))
}

#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct HttpStreamEvent {
    stream_id: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    headers: Option<std::collections::BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    data_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

/// Stream an HTTP(S) request on behalf of a plugin's `http`/`https` client or
/// `jasper.net.stream`. Uses the exact same `GateResolver`, redirect checks,
/// and native dialog questions as [`plugin_request_url`].
#[tauri::command]
pub async fn plugin_request_url_stream(
    app: AppHandle,
    state: Session,
    req: PluginHttpRequest,
    plugin_id: Option<String>,
    stream_id: String,
    worker_token: Option<String>,
) -> Result<(), VaultError> {
    validate_http_url(&req.url)?;
    let vault_id = state.active_vault_id().ok_or(VaultError::NoVault)?;
    let worker = super::plugin_worker::resolve_worker_token(&state, worker_token.as_deref())?;
    let net = state.plugin_net();
    let cancel = net
        .streams
        .register(&stream_id)
        .map_err(|e| VaultError::Io(e.to_owned()))?;
    let plugin = match &worker {
        Some(w) => w.plugin_id.clone(),
        None => {
            let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            known_plugin(&cfg, &vault_id, plugin_id.as_deref())
        }
    };
    let req = Arc::new(req);
    let mut last = None;
    let outcome: Result<(), VaultError> = async {
        for _ in 0..=MAX_HTTP_REDIRECTS + 1 {
            let gate = Gate::with_ceiling(
                Arc::clone(&net),
                saved_for(&state, &vault_id),
                &plugin,
                worker.clone(),
            );
            let (attempt, body, flag) = (Arc::clone(&gate), Arc::clone(&req), Arc::clone(&cancel));
            let (app_h, label, sid_h) = (app.clone(), state.label.clone(), stream_id.clone());
            let (app_c, label_c, sid_c) = (app.clone(), state.label.clone(), stream_id.clone());
            let result = blocking(move || {
                send_plugin_request_stream(
                    &plugin_http_stream_agent(attempt),
                    &body,
                    &flag,
                    |status, headers| {
                        let _ = emit_to_session(
                            &app_h,
                            &label,
                            HTTP_STREAM_EVENT,
                            HttpStreamEvent {
                                stream_id: sid_h.clone(),
                                kind: "headers",
                                status: Some(status),
                                headers: Some(headers),
                                data_base64: None,
                                message: None,
                            },
                        );
                    },
                    |chunk| {
                        let _ = emit_to_session(
                            &app_c,
                            &label_c,
                            HTTP_STREAM_EVENT,
                            HttpStreamEvent {
                                stream_id: sid_c.clone(),
                                kind: "chunk",
                                status: None,
                                headers: None,
                                data_base64: Some(base64_encode(chunk)),
                                message: None,
                            },
                        );
                    },
                )
            })
            .await;
            let Some(refusal) = gate.refusal() else {
                return result;
            };
            handle_refusal(
                &app,
                &state,
                &vault_id,
                &net,
                &plugin,
                req.method.as_deref(),
                &refusal,
            )
            .await?;
            last = Some(VaultError::Io(refusal.to_string()));
        }
        Err(last.unwrap_or(VaultError::NotFound))
    }
    .await;
    net.streams.remove(&stream_id);
    match &outcome {
        Ok(()) => {
            let _ = emit_to_session(
                &app,
                &state.label,
                HTTP_STREAM_EVENT,
                HttpStreamEvent {
                    stream_id,
                    kind: "end",
                    status: None,
                    headers: None,
                    data_base64: None,
                    message: None,
                },
            );
        }
        Err(err) => {
            let _ = emit_to_session(
                &app,
                &state.label,
                HTTP_STREAM_EVENT,
                HttpStreamEvent {
                    stream_id,
                    kind: "error",
                    status: None,
                    headers: None,
                    data_base64: None,
                    message: Some(err.to_string()),
                },
            );
        }
    }
    outcome
}

/// Abort an active plugin HTTP stream by id.
#[tauri::command]
pub fn plugin_abort_http_stream(state: Session, stream_id: String) -> bool {
    state.plugin_net().streams.abort(&stream_id)
}

/// Change this vault's saved answers and write `jasper.json`.
fn update(
    app: &AppHandle,
    state: &VaultSession,
    vault_id: &str,
    change: impl FnOnce(&mut PluginPermissions),
) -> Result<(), SettingsError> {
    {
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        change(
            cfg.plugin_permissions
                .entry(vault_id.to_owned())
                .or_default(),
        );
    }
    crate::config::persist(app, &state.config)
}

fn open_vault_id(state: &VaultSession) -> Result<String, SettingsError> {
    state
        .active_vault_id()
        .ok_or_else(|| SettingsError::Io("no vault is open".into()))
}

/// Addresses plugins contacted since this vault was opened, and the rules.
#[tauri::command]
pub fn plugin_connections(state: Session) -> Result<ConnectionsView, SettingsError> {
    let vault_id = open_vault_id(&state)?;
    Ok(state.plugin_net().view(&saved_for(&state, &vault_id)))
}

/// Stop every plugin in this vault from reaching `address`'s host.
#[tauri::command]
pub async fn plugin_block_host(
    app: AppHandle,
    state: Session,
    address: String,
) -> Result<(), SettingsError> {
    blocking(move || {
        let vault_id = open_vault_id(&state)?;
        let target =
            Target::parse(&address).ok_or_else(|| SettingsError::Io("invalid address".into()))?;
        if saved_for(&state, &vault_id).blocked_hosts.len() >= MAX_BLOCKED {
            return Err(SettingsError::Io("too many blocked addresses".into()));
        }
        update(&app, &state, &vault_id, |saved| {
            saved.blocked_hosts.insert(target.host);
        })
    })
    .await
}

/// Take back a block, if the user agrees. Returns whether it is gone.
#[tauri::command]
pub async fn plugin_unblock_host(
    app: AppHandle,
    state: Session,
    address: String,
) -> Result<bool, SettingsError> {
    let vault_id = open_vault_id(&state)?;
    let target =
        Target::parse(&address).ok_or_else(|| SettingsError::Io("invalid address".into()))?;
    if !saved_for(&state, &vault_id)
        .blocked_hosts
        .contains(&target.host)
    {
        return Ok(true);
    }
    let message = format!(
        "Plugins in this vault will be able to connect to this address again.\n\n\
         Address: {}\n\nContinue only if you chose to unblock it.",
        single_line_display(&target.host)
    );
    if !confirm(&app, &state, "Unblock this address?", message, "Unblock").await? {
        return Ok(false);
    }
    blocking(move || {
        update(&app, &state, &vault_id, |saved| {
            saved.blocked_hosts.remove(&target.host);
        })
    })
    .await?;
    Ok(true)
}

/// Take back "always" or "for now": the plugin is asked about again.
#[tauri::command]
pub async fn plugin_revoke_connection(
    app: AppHandle,
    state: Session,
    plugin_id: String,
    address: String,
) -> Result<(), SettingsError> {
    blocking(move || {
        let vault_id = open_vault_id(&state)?;
        state.plugin_net().forget(&plugin_id, &address);
        update(&app, &state, &vault_id, |saved| {
            if let Some(keys) = saved.connect.get_mut(&plugin_id) {
                keys.remove(&address);
                if keys.is_empty() {
                    saved.connect.remove(&plugin_id);
                }
            }
        })
    })
    .await
}

/// Turn "ask before new addresses" on, or off if the user agrees. Returns the
/// setting now in force.
#[tauri::command]
pub async fn plugin_set_ask_new_hosts(
    app: AppHandle,
    state: Session,
    ask: bool,
) -> Result<bool, SettingsError> {
    let vault_id = open_vault_id(&state)?;
    if saved_for(&state, &vault_id).ask_new_hosts == ask {
        return Ok(ask);
    }
    if !ask {
        let message = "Plugins in this vault will be able to connect to any internet \
                       address without asking. Your computer and local network still ask.\n\n\
                       Continue only if you chose to turn this off."
            .to_owned();
        if !confirm(&app, &state, "Stop asking?", message, "Stop Asking").await? {
            return Ok(true);
        }
    }
    blocking(move || {
        update(&app, &state, &vault_id, |saved| saved.ask_new_hosts = ask)?;
        Ok(ask)
    })
    .await
}

/// A yes/cancel native dialog, refused while another question is open.
async fn confirm(
    app: &AppHandle,
    state: &VaultSession,
    title: &str,
    message: String,
    yes: &str,
) -> Result<bool, SettingsError> {
    let Ok(_one_at_a_time) = ASKING.try_lock() else {
        return Err(SettingsError::Io(
            "another question is waiting for your answer".into(),
        ));
    };
    let ask = dialog(app, state, title, message).buttons(MessageDialogButtons::OkCancelCustom(
        yes.into(),
        "Cancel".into(),
    ));
    Ok(blocking(move || ask.blocking_show()).await)
}

#[cfg(test)]
#[path = "plugin_permissions_tests.rs"]
mod tests;
