//! How an approved plugin's code reaches the page: as a script the webview
//! loads from `jasper-plugin://localhost/<ticket>/<id>.js`, never as text for `eval`.
//!
//! That lets the page's CSP drop `'unsafe-eval'`, and it moves the last check
//! out of the page: the only script this scheme serves is the exact text that
//! was hashed against the pin.
//!
//! - One ticket per load, random, used once, and only from the window that
//!   asked. The approval is checked again when the script is fetched.
//! - A worker plugin gets its code as text (the host builds the Worker from
//!   it) and never a ticket, so its approval cannot turn into page execution.
//! - Keep this scheme apart from `jasper-vault`: that one serves whatever is in
//!   the vault and must never be a script source.

use std::collections::HashMap;
use std::sync::Mutex;

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::Serialize;
use tauri::http::{header, response::Builder as ResponseBuilder, Response, StatusCode};
use tauri::{Manager, Runtime, UriSchemeContext};

use super::plugin_pin::{is_worker, PluginPin};
use super::plugins::{read_trusted_plugin_at, TrustedPlugin};
use crate::plugins::PluginManifest;
use crate::session::{Session, VaultSession};
use crate::{AppState, VaultError, PLUGIN_SCHEME};

/// Parameters of the function a plugin's code is wrapped in. The loader passes
/// the values by these names, so the two lists must stay equal
/// (`_PLUGIN_WRAPPER_PARAMS` in `plugin_loader.js`; a test compares them).
const WRAPPER_PARAMS: &str =
    "module,exports,require,console,setTimeout,setInterval,clearTimeout,clearInterval,\
     Promise,Array,Object,String,Number,Boolean,RegExp,Error,Date,JSON,Math,\
     parseInt,parseFloat,isNaN,isFinite,Buffer,process,global,SharedArrayBuffer,window,undefined";

struct Script {
    ticket: String,
    vault_id: String,
    pin: PluginPin,
    body: String,
}

/// Scripts prepared for this window and not fetched yet. One per plugin: a
/// bundle can be 32 MB, so asking again replaces the one waiting.
#[derive(Default)]
pub(crate) struct PluginScripts(Mutex<HashMap<String, Script>>);

impl PluginScripts {
    fn slots(&self) -> std::sync::MutexGuard<'_, HashMap<String, Script>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn clear(&self) {
        self.slots().clear();
    }

    /// Hands a script out once.
    fn take(&self, ticket: &str) -> Option<(String, Script)> {
        let mut slots = self.slots();
        let plugin_id = slots
            .iter()
            .find_map(|(id, s)| (s.ticket == ticket).then(|| id.clone()))?;
        slots.remove_entry(&plugin_id)
    }
}

/// What the loader needs to run one plugin: `url` for a plugin that runs in the
/// page, `code` for one that runs in a Worker. Never both.
#[derive(Debug, Clone, Serialize)]
pub struct PreparedPlugin {
    pub manifest: PluginManifest,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// The plugin's text as a script. It leaves its function on its own `<script>`
/// element, so two loads cannot mix and no global appears. No forced
/// "use strict": Obsidian runs bundles as they are.
///
/// `Blob` sits in an outer function, not in the list: a bundle that declares
/// its own `const Blob` would be a syntax error next to a parameter.
fn wrap(code: &str) -> String {
    format!(
        "document.currentScript.__jasperFactory=(function(Blob){{return function({WRAPPER_PARAMS}){{\n{code}\n\
         return module.exports;}};}});"
    )
}

/// The id at the end is for error traces only, the ticket decides. WebView2
/// has no custom schemes, see `protocol::resource_prefix`.
fn script_url(ticket: &str, plugin_id: &str, http_form: bool) -> String {
    const NAME: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    let name = utf8_percent_encode(plugin_id, NAME);
    if http_form {
        format!("http://{PLUGIN_SCHEME}.localhost/{ticket}/{name}.js")
    } else {
        format!("{PLUGIN_SCHEME}://localhost/{ticket}/{name}.js")
    }
}

/// Verify an approved plugin against its pin and make it ready to run. The
/// bytes hashed are the bytes served, so a sync client cannot swap the file
/// between the check and the run.
#[tauri::command]
pub async fn prepare_trusted_plugin(
    state: Session,
    plugin_id: String,
) -> Result<PreparedPlugin, VaultError> {
    super::helpers::blocking(move || {
        let (vault_root, vault_id) = super::restricted::unrestricted(&state)?;
        // Snapshot config so the lock isn't held across file IO.
        let cfg = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let TrustedPlugin {
            code,
            manifest,
            pin,
        } = read_trusted_plugin_at(&cfg, &vault_root, &vault_id, &plugin_id)?;
        super::restricted::check_approval(&state, &cfg, &vault_id, &plugin_id)?;
        if is_worker(&manifest) {
            return Ok(PreparedPlugin {
                manifest,
                url: None,
                code: Some(code),
            });
        }
        let ticket = crate::new_session_token();
        let url = script_url(&ticket, &plugin_id, cfg!(windows));
        let body = wrap(&code);
        state.plugin_scripts.slots().insert(
            plugin_id,
            Script {
                ticket,
                vault_id,
                pin,
                body,
            },
        );
        Ok(PreparedPlugin {
            manifest,
            url: Some(url),
            code: None,
        })
    })
    .await
}

/// The script behind `uri`, if this window prepared it and it is still
/// approved. The ticket is spent either way.
fn redeem(state: &VaultSession, uri: &str) -> Option<String> {
    let rest = uri.strip_prefix(PLUGIN_SCHEME)?.strip_prefix("://")?;
    let ticket = rest.strip_prefix("localhost/")?.split('/').next()?;
    let (plugin_id, script) = state.plugin_scripts.take(ticket)?;
    let (_, active) = super::restricted::unrestricted(state).ok()?;
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let approved = active == script.vault_id
        && PluginPin::stored(&cfg, &active, &plugin_id).as_ref() == Some(&script.pin);
    approved.then_some(script.body)
}

/// The app origin to answer with. The page loads the script with CORS, because
/// without it the browser hides the message of a syntax error.
fn app_origin(origin: Option<&str>) -> &str {
    let own = |o: &str| {
        matches!(
            o,
            "tauri://localhost" | "http://tauri.localhost" | "https://tauri.localhost"
        ) || (cfg!(debug_assertions)
            && (o.starts_with("http://localhost:") || o.starts_with("http://127.0.0.1:")))
    };
    match origin {
        Some(o) if own(o) => o,
        _ if cfg!(windows) => "http://tauri.localhost",
        _ => "tauri://localhost",
    }
}

fn respond(script: Option<String>, origin: Option<&str>) -> Response<Vec<u8>> {
    let (status, body) = match script {
        Some(body) => (StatusCode::OK, body),
        None => (StatusCode::FORBIDDEN, String::new()),
    };
    // A document on this scheme would count as local to Tauri's IPC, so it must
    // never be one (navigation is refused too, see `nav_policy`).
    ResponseBuilder::new()
        .status(status)
        .header(header::CONTENT_TYPE, "text/javascript; charset=utf-8")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, app_origin(origin))
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_FRAME_OPTIONS, "DENY")
        .header("Content-Security-Policy", "sandbox")
        .header("X-Content-Type-Options", "nosniff")
        .body(body.into_bytes())
        .unwrap()
}

/// Runs on the main thread, so it only finds the session there. The label comes
/// from Tauri, not from the request. Pop-outs share their owner's session but
/// run no plugins, and Web Viewer pages have no session: neither gets a script.
pub(crate) fn handle_plugin_uri<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    let label = ctx.webview_label();
    let session = ctx
        .app_handle()
        .try_state::<AppState>()
        .and_then(|s| s.existing_session(label))
        .filter(|s| s.label == label);
    tauri::async_runtime::spawn_blocking(move || {
        let origin = request
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok());
        let script = session.and_then(|s| redeem(&s, &request.uri().to_string()));
        responder.respond(respond(script, origin));
    });
}

#[cfg(test)]
#[path = "plugin_script_tests.rs"]
mod tests;
